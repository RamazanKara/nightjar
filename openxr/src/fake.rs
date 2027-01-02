//! Lean deterministic in-memory OpenXR test double for unit tests without a headset.

use crate::abi::*;
use crate::runtime::{OpenXrError, OpenXrRuntime};
use crate::screen::{BlendMode, ScreenLayer};
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedFrame {
    pub blend_mode: BlendMode,
    pub has_passthrough_underlay: bool,
    pub layer: Option<ScreenLayer>,
}

#[derive(Clone, Default)]
pub struct LeakTracker(Arc<Mutex<HashSet<u64>>>);

impl LeakTracker {
    pub fn live_objects(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    fn insert(&self, id: u64) {
        self.0.lock().unwrap().insert(id);
    }
    fn remove(&self, id: u64) {
        self.0.lock().unwrap().remove(&id);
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
    session_running: bool,
    frame_waited: bool,
    frame_begun: bool,
    active_session: XrSession,
    events: VecDeque<XrEventDataBuffer>,
    pub submitted_frames: Vec<RecordedFrame>,
    leaks: LeakTracker,
    current_refresh_hz: f32,
    requested_rates: Arc<Mutex<Vec<f32>>>,
    pub emit_stopping_on_exit_request: bool,
    end_session_calls: Arc<Mutex<u32>>,
    request_exit_calls: Arc<Mutex<u32>>,
    pub suggested_profiles: Vec<XrPath>,
    pub reject_profile: Option<XrPath>,
}

impl FakeOpenXrRuntime {
    pub fn with_extensions(exts: &[&str]) -> Self {
        Self {
            extensions: exts.iter().map(|s| (*s).to_string()).collect(),
            next_id: 1,
            next_surface_addr: 0x1000,
            frame_clock_ns: 1_000_000_000,
            frame_period_ns: 11_111_111,
            next_should_render: true,
            fail_next_wait_with_session_lost: false,
            head_pose: XrPosef::IDENTITY,
            synced_action_count: 0,
            session_running: false,
            frame_waited: false,
            frame_begun: false,
            active_session: XR_NULL_HANDLE,
            events: VecDeque::new(),
            submitted_frames: Vec::new(),
            leaks: LeakTracker::default(),
            current_refresh_hz: 72.0,
            requested_rates: Arc::new(Mutex::new(Vec::new())),
            emit_stopping_on_exit_request: false,
            end_session_calls: Arc::new(Mutex::new(0)),
            request_exit_calls: Arc::new(Mutex::new(0)),
            suggested_profiles: Vec::new(),
            reject_profile: None,
        }
    }

    pub fn quest3_like() -> Self {
        Self::with_extensions(&[
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
            XR_KHR_OPENGL_ES_ENABLE_EXT,
            XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
            XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT,
            XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT,
            XR_FB_PASSTHROUGH_EXT,
            XR_FB_DISPLAY_REFRESH_RATE_EXT,
        ])
    }

    pub fn steam_frame_lepton_without_surface_swapchain() -> Self {
        Self::with_extensions(&[
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
            XR_KHR_OPENGL_ES_ENABLE_EXT,
            XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT,
            XR_FB_DISPLAY_REFRESH_RATE_EXT,
        ])
    }

    pub fn without_cylinder() -> Self {
        Self::with_extensions(&[
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
            XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
        ])
    }

    pub fn rate_log(&self) -> Arc<Mutex<Vec<f32>>> {
        self.requested_rates.clone()
    }
    pub fn end_session_calls(&self) -> Arc<Mutex<u32>> {
        self.end_session_calls.clone()
    }

    pub fn request_exit_calls(&self) -> Arc<Mutex<u32>> {
        self.request_exit_calls.clone()
    }
    pub fn leak_tracker(&self) -> LeakTracker {
        self.leaks.clone()
    }

    fn push_event<T>(&mut self, ev: T) {
        let mut buf = XrEventDataBuffer::empty();
        unsafe {
            std::ptr::write((&mut buf as *mut XrEventDataBuffer).cast::<T>(), ev);
        }
        self.events.push_back(buf);
    }

    pub fn push_session_state(&mut self, state: i32) {
        self.push_event(XrEventDataSessionStateChanged {
            ty: XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED,
            next: std::ptr::null(),
            session: self.active_session,
            state,
            time: self.frame_clock_ns,
        });
    }

    pub fn push_reference_space_change(&mut self, space_type: i32) {
        self.push_event(XrEventDataReferenceSpaceChangePending {
            ty: XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING,
            next: std::ptr::null(),
            session: self.active_session,
            reference_space_type: space_type,
            change_time: self.frame_clock_ns,
            pose_valid: XR_TRUE,
            pose_in_previous_space: XrPosef::IDENTITY,
        });
    }

    pub fn push_refresh_rate_changed(&mut self, from_hz: f32, to_hz: f32) {
        self.push_event(XrEventDataDisplayRefreshRateChangedFB {
            ty: XR_TYPE_EVENT_DATA_DISPLAY_REFRESH_RATE_CHANGED_FB,
            next: std::ptr::null(),
            from_display_refresh_rate: from_hz,
            to_display_refresh_rate: to_hz,
        });
    }

    fn alloc_tracked(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.leaks.insert(id);
        id
    }
}

macro_rules! fake_stubs {
    (
        mut { $( fn $mname:ident (&mut $mself:ident $( , $ma:ident : $mt:ty )* ) -> $mret:ty = $mval:expr ; )* }
        ref { $( fn $rname:ident (& $rself:ident $( , $ra:ident : $rt:ty )* ) -> $rret:ty = $rval:expr ; )* }
    ) => {
        $( fn $mname(&mut $mself $( , $ma : $mt )* ) -> $mret { $mval } )*
        $( fn $rname(& $rself $( , $ra : $rt )* ) -> $rret { $rval } )*
    };
}

impl OpenXrRuntime for FakeOpenXrRuntime {
    fake_stubs! {
        mut {
            fn destroy_instance(&mut self, id: XrInstance) -> () = self.leaks.remove(id);
            fn destroy_session(&mut self, id: XrSession) -> () = self.leaks.remove(id);
            fn destroy_space(&mut self, id: XrSpace) -> () = self.leaks.remove(id);
            fn destroy_swapchain(&mut self, id: XrSwapchain) -> () = self.leaks.remove(id);
            fn destroy_action_set(&mut self, id: XrActionSet) -> () = self.leaks.remove(id);
            fn destroy_action(&mut self, id: XrAction) -> () = self.leaks.remove(id);
            fn create_reference_space(&mut self, _s: XrSession, _t: i32) -> Result<XrSpace, OpenXrError> = Ok(self.alloc_tracked());
            fn acquire_swapchain_image(&mut self, _sc: XrSwapchain) -> Result<u32, OpenXrError> = Ok(0);
            fn wait_swapchain_image(&mut self, _sc: XrSwapchain) -> Result<(), OpenXrError> = Ok(());
            fn release_swapchain_image(&mut self, _sc: XrSwapchain) -> Result<(), OpenXrError> = Ok(());
            fn create_passthrough_fb(&mut self, _s: XrSession) -> Result<(XrPassthroughFB, XrPassthroughLayerFB), OpenXrError> = Ok((self.alloc_tracked(), self.alloc_tracked()));
            fn start_passthrough_fb(&mut self, _p: XrPassthroughFB) -> Result<(), OpenXrError> = Ok(());
            fn pause_passthrough_fb(&mut self, _p: XrPassthroughFB) -> Result<(), OpenXrError> = Ok(());
            fn create_action_set(&mut self, _i: XrInstance, _n: &str, _l: &str) -> Result<XrActionSet, OpenXrError> = Ok(self.alloc_tracked());
            fn create_action(&mut self, _s: XrActionSet, _n: &str, _l: &str, _t: i32, _p: &[XrPath]) -> Result<XrAction, OpenXrError> = Ok(self.alloc_tracked());
            fn attach_session_action_sets(&mut self, _s: XrSession, _a: &[XrActionSet]) -> Result<(), OpenXrError> = Ok(());
            fn create_action_space(&mut self, _s: XrSession, _a: XrAction, _p: XrPath) -> Result<XrSpace, OpenXrError> = Ok(self.alloc_tracked());
            fn sync_actions(&mut self, _s: XrSession, _a: XrActionSet) -> Result<(), OpenXrError> = { self.synced_action_count += 1; Ok(()) };
        }
        ref {
            fn enumerate_instance_extensions(&self) -> Result<Vec<String>, OpenXrError> = Ok(self.extensions.clone());
            fn get_instance_properties(&self, _i: XrInstance) -> Result<(String, XrVersion), OpenXrError> = Ok(("FakeOpenXR".into(), xr_make_version(1, 0, 34)));
            fn get_hmd_system(&self, _i: XrInstance) -> Result<XrSystemId, OpenXrError> = Ok(42);
            fn get_gles_graphics_requirements(&self, _i: XrInstance, _s: XrSystemId) -> Result<(), OpenXrError> = Ok(());
            fn enumerate_environment_blend_modes(&self, _i: XrInstance, _s: XrSystemId) -> Result<Vec<i32>, OpenXrError> = Ok(vec![XR_ENVIRONMENT_BLEND_MODE_OPAQUE, XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND]);
            fn enumerate_swapchain_formats(&self, _s: XrSession) -> Result<Vec<i64>, OpenXrError> = Ok(vec![0x8058, GL_SRGB8_ALPHA8]);
            fn enumerate_gles_swapchain_images(&self, _sc: XrSwapchain) -> Result<Vec<u32>, OpenXrError> = Ok(vec![101, 102, 103]);
            fn enumerate_display_refresh_rates(&self, _s: XrSession) -> Result<Vec<f32>, OpenXrError> = Ok(vec![72.0, 80.0, 90.0, 120.0]);
            fn get_display_refresh_rate(&self, _s: XrSession) -> Result<f32, OpenXrError> = Ok(self.current_refresh_hz);
            fn get_action_state_boolean(&self, _s: XrSession, _a: XrAction, _p: XrPath) -> Result<bool, OpenXrError> = Ok(false);
            fn get_action_state_float(&self, _s: XrSession, _a: XrAction, _p: XrPath) -> Result<f32, OpenXrError> = Ok(0.0);
            fn get_action_state_vector2f(&self, _s: XrSession, _a: XrAction, _p: XrPath) -> Result<(f32, f32), OpenXrError> = Ok((0.0, 0.0));
            fn locate_space(&self, _sp: XrSpace, _b: XrSpace, _t: XrTime) -> Result<Option<XrPosef>, OpenXrError> = Ok(Some(self.head_pose));
        }
    }

    fn suggest_interaction_profile_bindings(
        &mut self,
        _: XrInstance,
        profile: XrPath,
        _: &[XrActionSuggestedBinding],
    ) -> Result<(), OpenXrError> {
        if self.reject_profile == Some(profile) {
            return Err(OpenXrError::XrCallFailed(
                "xrSuggestInteractionProfileBindings",
                XR_ERROR_PATH_UNSUPPORTED,
            ));
        }
        self.suggested_profiles.push(profile);
        Ok(())
    }

    fn initialize_loader_android(
        &mut self,
        vm: *mut c_void,
        ctx: *mut c_void,
    ) -> Result<(), OpenXrError> {
        if vm.is_null() || ctx.is_null() {
            return Err(OpenXrError::XrCallFailed(
                "xrInitializeLoaderKHR",
                XR_ERROR_VALIDATION_FAILURE,
            ));
        }
        Ok(())
    }

    fn create_instance(
        &mut self,
        _: &str,
        exts: &[&str],
        _: Option<(*mut c_void, *mut c_void)>,
    ) -> Result<XrInstance, OpenXrError> {
        for ext in exts {
            if !self.extensions.iter().any(|e| e == ext) {
                return Err(OpenXrError::XrCallFailed(
                    "xrCreateInstance",
                    XR_ERROR_EXTENSION_NOT_PRESENT,
                ));
            }
        }
        Ok(self.alloc_tracked())
    }

    fn create_session(
        &mut self,
        _: XrInstance,
        _: XrSystemId,
        _: *const c_void,
    ) -> Result<XrSession, OpenXrError> {
        let id = self.alloc_tracked();
        self.active_session = id;
        Ok(id)
    }

    fn begin_session(&mut self, _: XrSession) -> Result<(), OpenXrError> {
        if self.session_running {
            return Err(OpenXrError::XrCallFailed(
                "xrBeginSession",
                XR_ERROR_SESSION_RUNNING,
            ));
        }
        self.session_running = true;
        Ok(())
    }

    fn request_exit_session(&mut self, _: XrSession) -> Result<(), OpenXrError> {
        *self.request_exit_calls.lock().unwrap() += 1;
        if !self.session_running {
            return Err(OpenXrError::XrCallFailed(
                "xrRequestExitSession",
                XR_ERROR_SESSION_NOT_RUNNING,
            ));
        }
        if self.emit_stopping_on_exit_request {
            self.push_session_state(XR_SESSION_STATE_STOPPING);
            Ok(())
        } else {
            Err(OpenXrError::XrCallFailed(
                "xrRequestExitSession",
                XR_ERROR_SESSION_NOT_RUNNING,
            ))
        }
    }

    fn end_session(&mut self, _: XrSession) -> Result<(), OpenXrError> {
        *self.end_session_calls.lock().unwrap() += 1;
        if !self.session_running {
            return Err(OpenXrError::XrCallFailed(
                "xrEndSession",
                XR_ERROR_SESSION_NOT_RUNNING,
            ));
        }
        self.session_running = false;
        Ok(())
    }

    fn create_android_surface_swapchain(
        &mut self,
        _: XrSession,
        w: u32,
        h: u32,
        _: Option<XrAndroidSurfaceSwapchainFlagsFB>,
    ) -> Result<(XrSwapchain, *mut c_void), OpenXrError> {
        if w == 0 || h == 0 {
            return Err(OpenXrError::XrCallFailed(
                "create_android_surface",
                XR_ERROR_VALIDATION_FAILURE,
            ));
        }
        self.next_surface_addr += 0x10;
        Ok((self.alloc_tracked(), self.next_surface_addr as *mut c_void))
    }

    fn create_gles_swapchain(
        &mut self,
        _: XrSession,
        w: u32,
        h: u32,
        _: i64,
    ) -> Result<XrSwapchain, OpenXrError> {
        if w == 0 || h == 0 {
            return Err(OpenXrError::XrCallFailed(
                "xrCreateSwapchain",
                XR_ERROR_VALIDATION_FAILURE,
            ));
        }
        Ok(self.alloc_tracked())
    }

    fn poll_event(&mut self, _: XrInstance) -> Result<Option<XrEventDataBuffer>, OpenXrError> {
        let Some(mut ev) = self.events.pop_front() else {
            return Ok(None);
        };
        if ev.ty == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED {
            let s = unsafe {
                &mut *(&mut ev as *mut XrEventDataBuffer).cast::<XrEventDataSessionStateChanged>()
            };
            if s.session == XR_NULL_HANDLE {
                s.session = self.active_session;
            }
        } else if ev.ty == XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING {
            let s = unsafe {
                &mut *(&mut ev as *mut XrEventDataBuffer)
                    .cast::<XrEventDataReferenceSpaceChangePending>()
            };
            if s.session == XR_NULL_HANDLE {
                s.session = self.active_session;
            }
        }
        Ok(Some(ev))
    }

    fn wait_frame(&mut self, _: XrSession) -> Result<XrFrameState, OpenXrError> {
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

    fn begin_frame(&mut self, _: XrSession) -> Result<(), OpenXrError> {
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

    fn request_display_refresh_rate(&mut self, _: XrSession, hz: f32) -> Result<(), OpenXrError> {
        self.current_refresh_hz = hz;
        self.requested_rates.lock().unwrap().push(hz);
        Ok(())
    }

    fn destroy_passthrough_fb(&mut self, pt: XrPassthroughFB, lay: XrPassthroughLayerFB) {
        self.leaks.remove(lay);
        self.leaks.remove(pt);
    }

    fn string_to_path(&self, _: XrInstance, path: &str) -> Result<XrPath, OpenXrError> {
        let mut h: u64 = 14695981039346656037;
        for b in path.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(1099511628211);
        }
        Ok(h.max(1))
    }

    fn end_frame(
        &mut self,
        _: XrSession,
        _: XrTime,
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
            blend_mode,
            has_passthrough_underlay: underlay.is_some(),
            layer: layers.first().copied().copied(),
        });
        Ok(())
    }
}
