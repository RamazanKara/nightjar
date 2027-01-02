//! OpenXR runtime abstraction and dynamic `libopenxr_loader.so` loader.

use crate::abi::*;
use crate::screen::{BlendMode, ScreenLayer};
use std::ffi::{CString, c_char, c_void};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenXrError {
    LoaderUnavailable(String),
    SymbolMissing(&'static str),
    ExtensionMissing(&'static str),
    InvalidConfig(&'static str),
    XrCallFailed(&'static str, XrResult),
    NullSurface,
}

impl fmt::Display for OpenXrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LoaderUnavailable(m) => write!(f, "OpenXR loader unavailable: {m}"),
            Self::SymbolMissing(s) => write!(f, "OpenXR symbol missing: {s}"),
            Self::ExtensionMissing(e) => write!(f, "required OpenXR extension absent: {e}"),
            Self::InvalidConfig(m) => write!(f, "invalid OpenXR configuration: {m}"),
            Self::XrCallFailed(op, c) => write!(f, "{op} failed with XrResult({c})"),
            Self::NullSurface => write!(f, "OpenXR returned a null Android Surface"),
        }
    }
}

impl std::error::Error for OpenXrError {}

pub trait OpenXrRuntime {
    fn initialize_loader_android(
        &mut self,
        vm: *mut c_void,
        ctx: *mut c_void,
    ) -> Result<(), OpenXrError>;
    fn enumerate_instance_extensions(&self) -> Result<Vec<String>, OpenXrError>;
    fn create_instance(
        &mut self,
        app_name: &str,
        extensions: &[&str],
        android: Option<(*mut c_void, *mut c_void)>,
    ) -> Result<XrInstance, OpenXrError>;
    fn destroy_instance(&mut self, instance: XrInstance);
    fn get_instance_properties(
        &self,
        instance: XrInstance,
    ) -> Result<(String, XrVersion), OpenXrError>;
    fn get_hmd_system(&self, instance: XrInstance) -> Result<XrSystemId, OpenXrError>;
    fn get_gles_graphics_requirements(
        &self,
        instance: XrInstance,
        system_id: XrSystemId,
    ) -> Result<(), OpenXrError>;
    fn enumerate_environment_blend_modes(
        &self,
        instance: XrInstance,
        system_id: XrSystemId,
    ) -> Result<Vec<i32>, OpenXrError>;
    fn create_session(
        &mut self,
        instance: XrInstance,
        system_id: XrSystemId,
        graphics_binding_next: *const c_void,
    ) -> Result<XrSession, OpenXrError>;
    fn destroy_session(&mut self, session: XrSession);
    fn begin_session(&mut self, session: XrSession) -> Result<(), OpenXrError>;
    fn request_exit_session(&mut self, session: XrSession) -> Result<(), OpenXrError>;
    fn end_session(&mut self, session: XrSession) -> Result<(), OpenXrError>;
    fn create_reference_space(
        &mut self,
        session: XrSession,
        space_type: i32,
    ) -> Result<XrSpace, OpenXrError>;
    fn destroy_space(&mut self, space: XrSpace);
    fn create_android_surface_swapchain(
        &mut self,
        session: XrSession,
        width: u32,
        height: u32,
        fb_flags: Option<XrAndroidSurfaceSwapchainFlagsFB>,
    ) -> Result<(XrSwapchain, *mut c_void), OpenXrError>;
    fn enumerate_swapchain_formats(&self, session: XrSession) -> Result<Vec<i64>, OpenXrError>;
    fn create_gles_swapchain(
        &mut self,
        session: XrSession,
        width: u32,
        height: u32,
        format: i64,
    ) -> Result<XrSwapchain, OpenXrError>;
    fn enumerate_gles_swapchain_images(
        &self,
        swapchain: XrSwapchain,
    ) -> Result<Vec<u32>, OpenXrError>;
    fn acquire_swapchain_image(&mut self, swapchain: XrSwapchain) -> Result<u32, OpenXrError>;
    fn wait_swapchain_image(&mut self, swapchain: XrSwapchain) -> Result<(), OpenXrError>;
    fn release_swapchain_image(&mut self, swapchain: XrSwapchain) -> Result<(), OpenXrError>;
    fn destroy_swapchain(&mut self, swapchain: XrSwapchain);
    fn poll_event(
        &mut self,
        instance: XrInstance,
    ) -> Result<Option<XrEventDataBuffer>, OpenXrError>;
    fn wait_frame(&mut self, session: XrSession) -> Result<XrFrameState, OpenXrError>;
    fn begin_frame(&mut self, session: XrSession) -> Result<(), OpenXrError>;
    fn enumerate_display_refresh_rates(&self, session: XrSession) -> Result<Vec<f32>, OpenXrError>;
    fn get_display_refresh_rate(&self, session: XrSession) -> Result<f32, OpenXrError>;
    fn request_display_refresh_rate(
        &mut self,
        session: XrSession,
        refresh_rate: f32,
    ) -> Result<(), OpenXrError>;
    fn create_passthrough_fb(
        &mut self,
        session: XrSession,
    ) -> Result<(XrPassthroughFB, XrPassthroughLayerFB), OpenXrError>;
    fn start_passthrough_fb(&mut self, passthrough: XrPassthroughFB) -> Result<(), OpenXrError>;
    fn pause_passthrough_fb(&mut self, passthrough: XrPassthroughFB) -> Result<(), OpenXrError>;
    fn destroy_passthrough_fb(&mut self, passthrough: XrPassthroughFB, layer: XrPassthroughLayerFB);
    fn string_to_path(&self, instance: XrInstance, path: &str) -> Result<XrPath, OpenXrError>;
    fn create_action_set(
        &mut self,
        instance: XrInstance,
        name: &str,
        localized: &str,
    ) -> Result<XrActionSet, OpenXrError>;
    fn destroy_action_set(&mut self, action_set: XrActionSet);
    fn create_action(
        &mut self,
        action_set: XrActionSet,
        name: &str,
        localized: &str,
        action_type: i32,
        subaction_paths: &[XrPath],
    ) -> Result<XrAction, OpenXrError>;
    fn destroy_action(&mut self, action: XrAction);
    fn suggest_interaction_profile_bindings(
        &mut self,
        instance: XrInstance,
        profile_path: XrPath,
        bindings: &[XrActionSuggestedBinding],
    ) -> Result<(), OpenXrError>;
    fn attach_session_action_sets(
        &mut self,
        session: XrSession,
        action_sets: &[XrActionSet],
    ) -> Result<(), OpenXrError>;
    fn create_action_space(
        &mut self,
        session: XrSession,
        action: XrAction,
        subaction_path: XrPath,
    ) -> Result<XrSpace, OpenXrError>;
    fn sync_actions(
        &mut self,
        session: XrSession,
        action_set: XrActionSet,
    ) -> Result<(), OpenXrError>;
    fn get_action_state_boolean(
        &self,
        session: XrSession,
        action: XrAction,
        subaction_path: XrPath,
    ) -> Result<bool, OpenXrError>;
    fn get_action_state_float(
        &self,
        session: XrSession,
        action: XrAction,
        subaction_path: XrPath,
    ) -> Result<f32, OpenXrError>;
    fn get_action_state_vector2f(
        &self,
        session: XrSession,
        action: XrAction,
        subaction_path: XrPath,
    ) -> Result<(f32, f32), OpenXrError>;
    fn locate_space(
        &self,
        space: XrSpace,
        base_space: XrSpace,
        time: XrTime,
    ) -> Result<Option<XrPosef>, OpenXrError>;
    fn end_frame(
        &mut self,
        session: XrSession,
        display_time: XrTime,
        blend_mode: BlendMode,
        underlay: Option<*const XrCompositionLayerBaseHeader>,
        layers: &[&ScreenLayer],
    ) -> Result<(), OpenXrError>;
}

macro_rules! define_instance_procs {
    (
        req { $( $rf:ident : $rname:literal => unsafe extern "C" fn( $( $rt:ty ),* ) -> XrResult ; )* }
        opt { $( $of:ident : $oname:literal => unsafe extern "C" fn( $( $ot:ty ),* ) -> XrResult ; )* }
    ) => {
        struct InstanceProcs {
            $( $rf : unsafe extern "C" fn( $( $rt ),* ) -> XrResult, )*
            $( $of : Option<unsafe extern "C" fn( $( $ot ),* ) -> XrResult>, )*
        }
        impl InstanceProcs {
            unsafe fn load(rt: &DynamicOpenXrRuntime, inst: XrInstance) -> Result<Self, OpenXrError> {
                Ok(Self {
                    $( $rf : unsafe { rt.load_proc(inst, $rname)? }, )*
                    $( $of : unsafe { rt.load_proc(inst, $oname).ok() }, )*
                })
            }
        }
    };
}

define_instance_procs! {
    req {
        destroy_instance: "xrDestroyInstance" => unsafe extern "C" fn(XrInstance) -> XrResult;
        get_instance_properties: "xrGetInstanceProperties" => unsafe extern "C" fn(XrInstance, *mut XrInstanceProperties) -> XrResult;
        get_system: "xrGetSystem" => unsafe extern "C" fn(XrInstance, *const XrSystemGetInfo, *mut XrSystemId) -> XrResult;
        enumerate_environment_blend_modes: "xrEnumerateEnvironmentBlendModes" => unsafe extern "C" fn(XrInstance, XrSystemId, i32, u32, *mut u32, *mut i32) -> XrResult;
        create_session: "xrCreateSession" => unsafe extern "C" fn(XrInstance, *const XrSessionCreateInfo, *mut XrSession) -> XrResult;
        destroy_session: "xrDestroySession" => unsafe extern "C" fn(XrSession) -> XrResult;
        begin_session: "xrBeginSession" => unsafe extern "C" fn(XrSession, *const XrSessionBeginInfo) -> XrResult;
        request_exit_session: "xrRequestExitSession" => unsafe extern "C" fn(XrSession) -> XrResult;
        end_session: "xrEndSession" => unsafe extern "C" fn(XrSession) -> XrResult;
        create_reference_space: "xrCreateReferenceSpace" => unsafe extern "C" fn(XrSession, *const XrReferenceSpaceCreateInfo, *mut XrSpace) -> XrResult;
        destroy_space: "xrDestroySpace" => unsafe extern "C" fn(XrSpace) -> XrResult;
        enumerate_swapchain_formats: "xrEnumerateSwapchainFormats" => unsafe extern "C" fn(XrSession, u32, *mut u32, *mut i64) -> XrResult;
        create_swapchain: "xrCreateSwapchain" => unsafe extern "C" fn(XrSession, *const XrSwapchainCreateInfo, *mut XrSwapchain) -> XrResult;
        enumerate_swapchain_images: "xrEnumerateSwapchainImages" => unsafe extern "C" fn(XrSwapchain, u32, *mut u32, *mut XrSwapchainImageBaseHeader) -> XrResult;
        acquire_swapchain_image: "xrAcquireSwapchainImage" => unsafe extern "C" fn(XrSwapchain, *const XrSwapchainImageAcquireInfo, *mut u32) -> XrResult;
        wait_swapchain_image: "xrWaitSwapchainImage" => unsafe extern "C" fn(XrSwapchain, *const XrSwapchainImageWaitInfo) -> XrResult;
        release_swapchain_image: "xrReleaseSwapchainImage" => unsafe extern "C" fn(XrSwapchain, *const XrSwapchainImageReleaseInfo) -> XrResult;
        destroy_swapchain: "xrDestroySwapchain" => unsafe extern "C" fn(XrSwapchain) -> XrResult;
        poll_event: "xrPollEvent" => unsafe extern "C" fn(XrInstance, *mut XrEventDataBuffer) -> XrResult;
        wait_frame: "xrWaitFrame" => unsafe extern "C" fn(XrSession, *const XrFrameWaitInfo, *mut XrFrameState) -> XrResult;
        begin_frame: "xrBeginFrame" => unsafe extern "C" fn(XrSession, *const XrFrameBeginInfo) -> XrResult;
        end_frame: "xrEndFrame" => unsafe extern "C" fn(XrSession, *const XrFrameEndInfo) -> XrResult;
        string_to_path: "xrStringToPath" => unsafe extern "C" fn(XrInstance, *const c_char, *mut XrPath) -> XrResult;
        create_action_set: "xrCreateActionSet" => unsafe extern "C" fn(XrInstance, *const XrActionSetCreateInfo, *mut XrActionSet) -> XrResult;
        destroy_action_set: "xrDestroyActionSet" => unsafe extern "C" fn(XrActionSet) -> XrResult;
        create_action: "xrCreateAction" => unsafe extern "C" fn(XrActionSet, *const XrActionCreateInfo, *mut XrAction) -> XrResult;
        destroy_action: "xrDestroyAction" => unsafe extern "C" fn(XrAction) -> XrResult;
        suggest_bindings: "xrSuggestInteractionProfileBindings" => unsafe extern "C" fn(XrInstance, *const XrInteractionProfileSuggestedBinding) -> XrResult;
        attach_action_sets: "xrAttachSessionActionSets" => unsafe extern "C" fn(XrSession, *const XrSessionActionSetsAttachInfo) -> XrResult;
        create_action_space: "xrCreateActionSpace" => unsafe extern "C" fn(XrSession, *const XrActionSpaceCreateInfo, *mut XrSpace) -> XrResult;
        sync_actions: "xrSyncActions" => unsafe extern "C" fn(XrSession, *const XrActionsSyncInfo) -> XrResult;
        get_action_bool: "xrGetActionStateBoolean" => unsafe extern "C" fn(XrSession, *const XrActionStateGetInfo, *mut XrActionStateBoolean) -> XrResult;
        get_action_float: "xrGetActionStateFloat" => unsafe extern "C" fn(XrSession, *const XrActionStateGetInfo, *mut XrActionStateFloat) -> XrResult;
        get_action_vec2: "xrGetActionStateVector2f" => unsafe extern "C" fn(XrSession, *const XrActionStateGetInfo, *mut XrActionStateVector2f) -> XrResult;
        locate_space: "xrLocateSpace" => unsafe extern "C" fn(XrSpace, XrSpace, XrTime, *mut XrSpaceLocation) -> XrResult;
    }
    opt {
        get_gles_requirements: "xrGetOpenGLESGraphicsRequirementsKHR" => unsafe extern "C" fn(XrInstance, XrSystemId, *mut XrGraphicsRequirementsOpenGLESKHR) -> XrResult;
        create_swapchain_android_surface: "xrCreateSwapchainAndroidSurfaceKHR" => unsafe extern "C" fn(XrSession, *const XrSwapchainCreateInfo, *mut XrSwapchain, *mut *mut c_void) -> XrResult;
        enumerate_display_refresh_rates: "xrEnumerateDisplayRefreshRatesFB" => unsafe extern "C" fn(XrSession, u32, *mut u32, *mut f32) -> XrResult;
        get_display_refresh_rate: "xrGetDisplayRefreshRateFB" => unsafe extern "C" fn(XrSession, *mut f32) -> XrResult;
        request_display_refresh_rate: "xrRequestDisplayRefreshRateFB" => unsafe extern "C" fn(XrSession, f32) -> XrResult;
        create_passthrough_fb: "xrCreatePassthroughFB" => unsafe extern "C" fn(XrSession, *const XrPassthroughCreateInfoFB, *mut XrPassthroughFB) -> XrResult;
        destroy_passthrough_fb: "xrDestroyPassthroughFB" => unsafe extern "C" fn(XrPassthroughFB) -> XrResult;
        passthrough_start_fb: "xrPassthroughStartFB" => unsafe extern "C" fn(XrPassthroughFB) -> XrResult;
        passthrough_pause_fb: "xrPassthroughPauseFB" => unsafe extern "C" fn(XrPassthroughFB) -> XrResult;
        create_passthrough_layer_fb: "xrCreatePassthroughLayerFB" => unsafe extern "C" fn(XrSession, *const XrPassthroughLayerCreateInfoFB, *mut XrPassthroughLayerFB) -> XrResult;
        destroy_passthrough_layer_fb: "xrDestroyPassthroughLayerFB" => unsafe extern "C" fn(XrPassthroughLayerFB) -> XrResult;
    }
}

pub struct DynamicOpenXrRuntime {
    lib_handle: *mut c_void,
    get_instance_proc_addr: PfnXrGetInstanceProcAddr,
    procs: Option<InstanceProcs>,
}

unsafe impl Send for DynamicOpenXrRuntime {}

impl DynamicOpenXrRuntime {
    pub const DEFAULT_LIBRARY_NAME: &'static str = "libopenxr_loader.so";

    pub fn open(library_name: &str) -> Result<Self, OpenXrError> {
        #[cfg(unix)]
        {
            let c_name = CString::new(library_name)
                .map_err(|_| OpenXrError::InvalidConfig("library name contains NUL"))?;
            let handle = unsafe { unix_dl::dlopen(c_name.as_ptr(), unix_dl::RTLD_NOW) };
            if handle.is_null() {
                return Err(OpenXrError::LoaderUnavailable(unix_dl::last_error()));
            }
            let raw_sym = unsafe { unix_dl::dlsym(handle, c"xrGetInstanceProcAddr".as_ptr()) };
            if raw_sym.is_null() {
                unsafe {
                    unix_dl::dlclose(handle);
                }
                return Err(OpenXrError::SymbolMissing("xrGetInstanceProcAddr"));
            }
            Ok(Self {
                lib_handle: handle,
                get_instance_proc_addr: unsafe {
                    std::mem::transmute::<*mut c_void, PfnXrGetInstanceProcAddr>(raw_sym)
                },
                procs: None,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = library_name;
            Err(OpenXrError::LoaderUnavailable(
                "dynamic OpenXR loader is Unix/Android only".into(),
            ))
        }
    }

    unsafe fn load_proc<T>(
        &self,
        instance: XrInstance,
        name: &'static str,
    ) -> Result<T, OpenXrError> {
        let c_name = CString::new(name).map_err(|_| OpenXrError::SymbolMissing(name))?;
        let mut func: Option<PfnXrVoidFunction> = None;
        check_xr(name, unsafe {
            (self.get_instance_proc_addr)(instance, c_name.as_ptr(), &mut func)
        })?;
        let ptr = func.ok_or(OpenXrError::SymbolMissing(name))?;
        Ok(unsafe { std::mem::transmute_copy(&ptr) })
    }

    fn procs(&self) -> Result<&InstanceProcs, OpenXrError> {
        self.procs
            .as_ref()
            .ok_or(OpenXrError::InvalidConfig("OpenXR instance not created"))
    }
}

impl Drop for DynamicOpenXrRuntime {
    fn drop(&mut self) {
        // Never dlclose libopenxr_loader.so: avoids Bionic __cxa_thread_finalize SIGSEGV on Android.
        self.lib_handle = std::ptr::null_mut();
    }
}

fn xr_enumerate<T: Clone>(
    init: T,
    op_count: &'static str,
    op_list: &'static str,
    call: impl Fn(u32, &mut u32, *mut T) -> XrResult,
) -> Result<Vec<T>, OpenXrError> {
    let mut count = 0u32;
    check_xr(op_count, call(0, &mut count, std::ptr::null_mut()))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut items = vec![init; count as usize];
    check_xr(op_list, call(count, &mut count, items.as_mut_ptr()))?;
    items.truncate(count as usize);
    Ok(items)
}

fn action_get_info(action: XrAction, subaction_path: XrPath) -> XrActionStateGetInfo {
    XrActionStateGetInfo {
        ty: XR_TYPE_ACTION_STATE_GET_INFO,
        next: std::ptr::null(),
        action,
        subaction_path,
    }
}

macro_rules! xr_destroy_fns {
    ($( fn $name:ident ($h:ty) => $proc:ident ; )*) => {
        $(
            fn $name(&mut self, id: $h) {
                if id != XR_NULL_HANDLE && let Ok(p) = self.procs() {
                    unsafe { let _ = (p.$proc)(id); }
                }
            }
        )*
    };
}

macro_rules! xr_opt_call {
    ($self:expr, $field:ident, $sym:literal, $( $arg:expr ),*) => {{
        let f = $self.procs()?.$field.ok_or(OpenXrError::SymbolMissing($sym))?;
        check_xr($sym, unsafe { f($( $arg ),*) })
    }};
}

impl OpenXrRuntime for DynamicOpenXrRuntime {
    xr_destroy_fns! {
        fn destroy_session(XrSession) => destroy_session;
        fn destroy_space(XrSpace) => destroy_space;
        fn destroy_swapchain(XrSwapchain) => destroy_swapchain;
        fn destroy_action_set(XrActionSet) => destroy_action_set;
        fn destroy_action(XrAction) => destroy_action;
    }

    fn initialize_loader_android(
        &mut self,
        vm: *mut c_void,
        ctx: *mut c_void,
    ) -> Result<(), OpenXrError> {
        let f: unsafe extern "C" fn(*const XrLoaderInitInfoBaseHeaderKHR) -> XrResult =
            unsafe { self.load_proc(XR_NULL_HANDLE, "xrInitializeLoaderKHR")? };
        let info = XrLoaderInitInfoAndroidKHR {
            ty: XR_TYPE_LOADER_INIT_INFO_ANDROID_KHR,
            next: std::ptr::null(),
            application_vm: vm,
            application_context: ctx,
        };
        check_xr("xrInitializeLoaderKHR", unsafe {
            f((&info as *const XrLoaderInitInfoAndroidKHR).cast())
        })
    }

    fn enumerate_instance_extensions(&self) -> Result<Vec<String>, OpenXrError> {
        let f: unsafe extern "C" fn(
            *const c_char,
            u32,
            *mut u32,
            *mut XrExtensionProperties,
        ) -> XrResult =
            unsafe { self.load_proc(XR_NULL_HANDLE, "xrEnumerateInstanceExtensionProperties")? };
        let props = xr_enumerate(
            XrExtensionProperties::empty(),
            "enum_inst_exts count",
            "enum_inst_exts list",
            |cap, cnt, ptr| unsafe { f(std::ptr::null(), cap, cnt, ptr) },
        )?;
        Ok(props
            .iter()
            .map(|p| read_cstr_buf(&p.extension_name))
            .collect())
    }

    fn create_instance(
        &mut self,
        app_name: &str,
        extensions: &[&str],
        android: Option<(*mut c_void, *mut c_void)>,
    ) -> Result<XrInstance, OpenXrError> {
        let f: unsafe extern "C" fn(*const XrInstanceCreateInfo, *mut XrInstance) -> XrResult =
            unsafe { self.load_proc(XR_NULL_HANDLE, "xrCreateInstance")? };
        let ext_cstrings: Vec<CString> = extensions
            .iter()
            .map(|e| CString::new(*e).map_err(|_| OpenXrError::InvalidConfig("extension NUL")))
            .collect::<Result<_, _>>()?;
        let ext_ptrs: Vec<*const c_char> = ext_cstrings.iter().map(|s| s.as_ptr()).collect();
        let android_info = android.map(|(vm, act)| XrInstanceCreateInfoAndroidKHR {
            ty: XR_TYPE_INSTANCE_CREATE_INFO_ANDROID_KHR,
            next: std::ptr::null(),
            application_vm: vm,
            application_activity: act,
        });
        let info = XrInstanceCreateInfo {
            ty: XR_TYPE_INSTANCE_CREATE_INFO,
            next: android_info
                .as_ref()
                .map_or(std::ptr::null(), |i| std::ptr::from_ref(i).cast()),
            create_flags: 0,
            application_info: XrApplicationInfo {
                application_name: copy_cstr_buf(app_name),
                application_version: 1,
                engine_name: copy_cstr_buf("Nightjar"),
                engine_version: 1,
                api_version: XR_API_VERSION_1_0,
            },
            enabled_api_layer_count: 0,
            enabled_api_layer_names: std::ptr::null(),
            enabled_extension_count: ext_ptrs.len() as u32,
            enabled_extension_names: if ext_ptrs.is_empty() {
                std::ptr::null()
            } else {
                ext_ptrs.as_ptr()
            },
        };
        let mut instance = XR_NULL_HANDLE;
        check_xr("xrCreateInstance", unsafe { f(&info, &mut instance) })?;
        self.procs = Some(unsafe { InstanceProcs::load(self, instance)? });
        Ok(instance)
    }

    fn destroy_instance(&mut self, id: XrInstance) {
        if let Some(p) = self.procs.take() {
            unsafe {
                let _ = (p.destroy_instance)(id);
            }
        }
    }
    fn get_instance_properties(&self, id: XrInstance) -> Result<(String, XrVersion), OpenXrError> {
        let mut props = XrInstanceProperties::empty();
        check_xr("xrGetInstanceProperties", unsafe {
            (self.procs()?.get_instance_properties)(id, &mut props)
        })?;
        Ok((read_cstr_buf(&props.runtime_name), props.runtime_version))
    }
    fn get_hmd_system(&self, id: XrInstance) -> Result<XrSystemId, OpenXrError> {
        let info = XrSystemGetInfo {
            ty: XR_TYPE_SYSTEM_GET_INFO,
            next: std::ptr::null(),
            form_factor: XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY,
        };
        let mut sys = XR_NULL_SYSTEM_ID;
        check_xr("xrGetSystem", unsafe {
            (self.procs()?.get_system)(id, &info, &mut sys)
        })?;
        Ok(sys)
    }
    fn get_gles_graphics_requirements(
        &self,
        id: XrInstance,
        sys: XrSystemId,
    ) -> Result<(), OpenXrError> {
        let mut reqs = XrGraphicsRequirementsOpenGLESKHR {
            ty: XR_TYPE_GRAPHICS_REQUIREMENTS_OPENGL_ES_KHR,
            next: std::ptr::null_mut(),
            min_api_version_supported: 0,
            max_api_version_supported: 0,
        };
        let f = self
            .procs()?
            .get_gles_requirements
            .ok_or(OpenXrError::SymbolMissing(
                "xrGetOpenGLESGraphicsRequirementsKHR",
            ))?;
        check_xr("gles_graphics_reqs", unsafe { f(id, sys, &mut reqs) })
    }
    fn enumerate_environment_blend_modes(
        &self,
        id: XrInstance,
        sys: XrSystemId,
    ) -> Result<Vec<i32>, OpenXrError> {
        let f = self.procs()?.enumerate_environment_blend_modes;
        xr_enumerate(
            0i32,
            "enum_blend_modes count",
            "enum_blend_modes list",
            |cap, cnt, ptr| unsafe {
                f(
                    id,
                    sys,
                    XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO,
                    cap,
                    cnt,
                    ptr,
                )
            },
        )
    }
    fn create_session(
        &mut self,
        id: XrInstance,
        sys: XrSystemId,
        next: *const c_void,
    ) -> Result<XrSession, OpenXrError> {
        let info = XrSessionCreateInfo {
            ty: XR_TYPE_SESSION_CREATE_INFO,
            next,
            create_flags: 0,
            system_id: sys,
        };
        let mut s = XR_NULL_HANDLE;
        check_xr("xrCreateSession", unsafe {
            (self.procs()?.create_session)(id, &info, &mut s)
        })?;
        Ok(s)
    }
    fn begin_session(&mut self, s: XrSession) -> Result<(), OpenXrError> {
        let info = XrSessionBeginInfo {
            ty: XR_TYPE_SESSION_BEGIN_INFO,
            next: std::ptr::null(),
            primary_view_configuration_type: XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO,
        };
        check_xr("xrBeginSession", unsafe {
            (self.procs()?.begin_session)(s, &info)
        })
    }
    fn request_exit_session(&mut self, s: XrSession) -> Result<(), OpenXrError> {
        check_xr("xrRequestExitSession", unsafe {
            (self.procs()?.request_exit_session)(s)
        })
    }
    fn end_session(&mut self, s: XrSession) -> Result<(), OpenXrError> {
        check_xr("xrEndSession", unsafe { (self.procs()?.end_session)(s) })
    }
    fn create_reference_space(&mut self, s: XrSession, st: i32) -> Result<XrSpace, OpenXrError> {
        let info = XrReferenceSpaceCreateInfo {
            ty: XR_TYPE_REFERENCE_SPACE_CREATE_INFO,
            next: std::ptr::null(),
            reference_space_type: st,
            pose_in_reference_space: XrPosef::IDENTITY,
        };
        let mut sp = XR_NULL_HANDLE;
        check_xr("xrCreateReferenceSpace", unsafe {
            (self.procs()?.create_reference_space)(s, &info, &mut sp)
        })?;
        Ok(sp)
    }
    fn create_android_surface_swapchain(
        &mut self,
        s: XrSession,
        width: u32,
        height: u32,
        fb_flags: Option<XrAndroidSurfaceSwapchainFlagsFB>,
    ) -> Result<(XrSwapchain, *mut c_void), OpenXrError> {
        let p = self.procs()?;
        let f = p
            .create_swapchain_android_surface
            .ok_or(OpenXrError::SymbolMissing(
                "xrCreateSwapchainAndroidSurfaceKHR",
            ))?;
        let fb = fb_flags.map(|create_flags| XrAndroidSurfaceSwapchainCreateInfoFB {
            ty: XR_TYPE_ANDROID_SURFACE_SWAPCHAIN_CREATE_INFO_FB,
            next: std::ptr::null(),
            create_flags,
        });
        let info = XrSwapchainCreateInfo {
            ty: XR_TYPE_SWAPCHAIN_CREATE_INFO,
            next: fb
                .as_ref()
                .map_or(std::ptr::null(), |x| std::ptr::from_ref(x).cast()),
            create_flags: 0,
            usage_flags: XR_SWAPCHAIN_USAGE_SAMPLED_BIT | XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT,
            format: 0,
            sample_count: 0,
            width,
            height,
            face_count: 0,
            array_size: 0,
            mip_count: 0,
        };
        let (mut sc, mut surf) = (XR_NULL_HANDLE, std::ptr::null_mut());
        check_xr("create_android_surface", unsafe {
            f(s, &info, &mut sc, &mut surf)
        })?;
        if surf.is_null() {
            unsafe {
                let _ = (p.destroy_swapchain)(sc);
            }
            return Err(OpenXrError::NullSurface);
        }
        Ok((sc, surf))
    }
    fn enumerate_swapchain_formats(&self, s: XrSession) -> Result<Vec<i64>, OpenXrError> {
        let f = self.procs()?.enumerate_swapchain_formats;
        xr_enumerate(
            0i64,
            "enum_swap_formats count",
            "enum_swap_formats list",
            |cap, cnt, ptr| unsafe { f(s, cap, cnt, ptr) },
        )
    }
    fn create_gles_swapchain(
        &mut self,
        s: XrSession,
        width: u32,
        height: u32,
        format: i64,
    ) -> Result<XrSwapchain, OpenXrError> {
        let info = XrSwapchainCreateInfo {
            ty: XR_TYPE_SWAPCHAIN_CREATE_INFO,
            next: std::ptr::null(),
            create_flags: 0,
            usage_flags: XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT,
            format,
            sample_count: 1,
            width,
            height,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        };
        let mut sc = XR_NULL_HANDLE;
        check_xr("xrCreateSwapchain", unsafe {
            (self.procs()?.create_swapchain)(s, &info, &mut sc)
        })?;
        Ok(sc)
    }
    fn enumerate_gles_swapchain_images(&self, sc: XrSwapchain) -> Result<Vec<u32>, OpenXrError> {
        let f = self.procs()?.enumerate_swapchain_images;
        let init = XrSwapchainImageOpenGLESKHR {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_OPENGL_ES_KHR,
            next: std::ptr::null_mut(),
            image: 0,
        };
        let imgs = xr_enumerate(
            init,
            "enum_swap_images count",
            "enum_swap_images list",
            |cap, cnt, ptr| unsafe { f(sc, cap, cnt, ptr.cast()) },
        )?;
        Ok(imgs.iter().map(|i| i.image).collect())
    }
    fn acquire_swapchain_image(&mut self, sc: XrSwapchain) -> Result<u32, OpenXrError> {
        let info = XrSwapchainImageAcquireInfo {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO,
            next: std::ptr::null(),
        };
        let mut idx = 0u32;
        check_xr("xrAcquireSwapchainImage", unsafe {
            (self.procs()?.acquire_swapchain_image)(sc, &info, &mut idx)
        })?;
        Ok(idx)
    }
    fn wait_swapchain_image(&mut self, sc: XrSwapchain) -> Result<(), OpenXrError> {
        let info = XrSwapchainImageWaitInfo {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO,
            next: std::ptr::null(),
            timeout: XR_INFINITE_DURATION,
        };
        check_xr("xrWaitSwapchainImage", unsafe {
            (self.procs()?.wait_swapchain_image)(sc, &info)
        })
    }
    fn release_swapchain_image(&mut self, sc: XrSwapchain) -> Result<(), OpenXrError> {
        let info = XrSwapchainImageReleaseInfo {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO,
            next: std::ptr::null(),
        };
        check_xr("xrReleaseSwapchainImage", unsafe {
            (self.procs()?.release_swapchain_image)(sc, &info)
        })
    }
    fn poll_event(&mut self, id: XrInstance) -> Result<Option<XrEventDataBuffer>, OpenXrError> {
        let mut buf = XrEventDataBuffer::empty();
        let res = unsafe { (self.procs()?.poll_event)(id, &mut buf) };
        if res == XR_EVENT_UNAVAILABLE {
            return Ok(None);
        }
        check_xr("xrPollEvent", res)?;
        Ok(Some(buf))
    }
    fn wait_frame(&mut self, s: XrSession) -> Result<XrFrameState, OpenXrError> {
        let info = XrFrameWaitInfo {
            ty: XR_TYPE_FRAME_WAIT_INFO,
            next: std::ptr::null(),
        };
        let mut st = XrFrameState {
            ty: XR_TYPE_FRAME_STATE,
            next: std::ptr::null_mut(),
            predicted_display_time: 0,
            predicted_display_period: 0,
            should_render: XR_FALSE,
        };
        check_xr("xrWaitFrame", unsafe {
            (self.procs()?.wait_frame)(s, &info, &mut st)
        })?;
        Ok(st)
    }
    fn begin_frame(&mut self, s: XrSession) -> Result<(), OpenXrError> {
        let info = XrFrameBeginInfo {
            ty: XR_TYPE_FRAME_BEGIN_INFO,
            next: std::ptr::null(),
        };
        check_xr("xrBeginFrame", unsafe {
            (self.procs()?.begin_frame)(s, &info)
        })
    }
    fn enumerate_display_refresh_rates(&self, s: XrSession) -> Result<Vec<f32>, OpenXrError> {
        let Some(f) = self.procs()?.enumerate_display_refresh_rates else {
            return Ok(Vec::new());
        };
        xr_enumerate(
            0.0f32,
            "enum_refresh_rates count",
            "enum_refresh_rates list",
            |cap, cnt, ptr| unsafe { f(s, cap, cnt, ptr) },
        )
    }
    fn get_display_refresh_rate(&self, s: XrSession) -> Result<f32, OpenXrError> {
        let mut hz = 0.0f32;
        xr_opt_call!(
            self,
            get_display_refresh_rate,
            "xrGetDisplayRefreshRateFB",
            s,
            &mut hz
        )?;
        Ok(hz)
    }
    fn request_display_refresh_rate(&mut self, s: XrSession, hz: f32) -> Result<(), OpenXrError> {
        xr_opt_call!(
            self,
            request_display_refresh_rate,
            "xrRequestDisplayRefreshRateFB",
            s,
            hz
        )
    }
    fn create_passthrough_fb(
        &mut self,
        s: XrSession,
    ) -> Result<(XrPassthroughFB, XrPassthroughLayerFB), OpenXrError> {
        let pt_info = XrPassthroughCreateInfoFB {
            ty: XR_TYPE_PASSTHROUGH_CREATE_INFO_FB,
            next: std::ptr::null(),
            flags: XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB,
        };
        let mut pt = XR_NULL_HANDLE;
        xr_opt_call!(
            self,
            create_passthrough_fb,
            "xrCreatePassthroughFB",
            s,
            &pt_info,
            &mut pt
        )?;
        let lay_info = XrPassthroughLayerCreateInfoFB {
            ty: XR_TYPE_PASSTHROUGH_LAYER_CREATE_INFO_FB,
            next: std::ptr::null(),
            passthrough: pt,
            flags: XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB,
            purpose: XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB,
        };
        let mut lay = XR_NULL_HANDLE;
        if let Err(err) = xr_opt_call!(
            self,
            create_passthrough_layer_fb,
            "xrCreatePassthroughLayerFB",
            s,
            &lay_info,
            &mut lay
        ) {
            if let Ok(p) = self.procs()
                && let Some(d) = p.destroy_passthrough_fb
            {
                unsafe {
                    let _ = d(pt);
                }
            }
            return Err(err);
        }
        Ok((pt, lay))
    }
    fn start_passthrough_fb(&mut self, pt: XrPassthroughFB) -> Result<(), OpenXrError> {
        xr_opt_call!(self, passthrough_start_fb, "xrPassthroughStartFB", pt)
    }
    fn pause_passthrough_fb(&mut self, pt: XrPassthroughFB) -> Result<(), OpenXrError> {
        xr_opt_call!(self, passthrough_pause_fb, "xrPassthroughPauseFB", pt)
    }
    fn destroy_passthrough_fb(&mut self, pt: XrPassthroughFB, lay: XrPassthroughLayerFB) {
        if let Ok(p) = self.procs() {
            if lay != XR_NULL_HANDLE
                && let Some(f) = p.destroy_passthrough_layer_fb
            {
                unsafe {
                    let _ = f(lay);
                }
            }
            if pt != XR_NULL_HANDLE
                && let Some(f) = p.destroy_passthrough_fb
            {
                unsafe {
                    let _ = f(pt);
                }
            }
        }
    }
    fn string_to_path(&self, id: XrInstance, path: &str) -> Result<XrPath, OpenXrError> {
        let c = CString::new(path).map_err(|_| OpenXrError::InvalidConfig("path NUL"))?;
        let mut out = XR_NULL_PATH;
        check_xr("xrStringToPath", unsafe {
            (self.procs()?.string_to_path)(id, c.as_ptr(), &mut out)
        })?;
        Ok(out)
    }
    fn create_action_set(
        &mut self,
        id: XrInstance,
        name: &str,
        localized: &str,
    ) -> Result<XrActionSet, OpenXrError> {
        let info = XrActionSetCreateInfo {
            ty: XR_TYPE_ACTION_SET_CREATE_INFO,
            next: std::ptr::null(),
            action_set_name: copy_cstr_buf(name),
            localized_action_set_name: copy_cstr_buf(localized),
            priority: 0,
        };
        let mut set = XR_NULL_HANDLE;
        check_xr("xrCreateActionSet", unsafe {
            (self.procs()?.create_action_set)(id, &info, &mut set)
        })?;
        Ok(set)
    }
    fn create_action(
        &mut self,
        set: XrActionSet,
        name: &str,
        localized: &str,
        action_type: i32,
        paths: &[XrPath],
    ) -> Result<XrAction, OpenXrError> {
        let info = XrActionCreateInfo {
            ty: XR_TYPE_ACTION_CREATE_INFO,
            next: std::ptr::null(),
            action_name: copy_cstr_buf(name),
            action_type,
            count_subaction_paths: paths.len() as u32,
            subaction_paths: if paths.is_empty() {
                std::ptr::null()
            } else {
                paths.as_ptr()
            },
            localized_action_name: copy_cstr_buf(localized),
        };
        let mut act = XR_NULL_HANDLE;
        check_xr("xrCreateAction", unsafe {
            (self.procs()?.create_action)(set, &info, &mut act)
        })?;
        Ok(act)
    }
    fn suggest_interaction_profile_bindings(
        &mut self,
        id: XrInstance,
        profile: XrPath,
        bindings: &[XrActionSuggestedBinding],
    ) -> Result<(), OpenXrError> {
        let info = XrInteractionProfileSuggestedBinding {
            ty: XR_TYPE_INTERACTION_PROFILE_SUGGESTED_BINDING,
            next: std::ptr::null(),
            interaction_profile: profile,
            count_suggested_bindings: bindings.len() as u32,
            suggested_bindings: bindings.as_ptr(),
        };
        check_xr("suggest_bindings", unsafe {
            (self.procs()?.suggest_bindings)(id, &info)
        })
    }
    fn attach_session_action_sets(
        &mut self,
        s: XrSession,
        sets: &[XrActionSet],
    ) -> Result<(), OpenXrError> {
        let info = XrSessionActionSetsAttachInfo {
            ty: XR_TYPE_SESSION_ACTION_SETS_ATTACH_INFO,
            next: std::ptr::null(),
            count_action_sets: sets.len() as u32,
            action_sets: sets.as_ptr(),
        };
        check_xr("xrAttachSessionActionSets", unsafe {
            (self.procs()?.attach_action_sets)(s, &info)
        })
    }
    fn create_action_space(
        &mut self,
        s: XrSession,
        action: XrAction,
        subaction_path: XrPath,
    ) -> Result<XrSpace, OpenXrError> {
        let info = XrActionSpaceCreateInfo {
            ty: XR_TYPE_ACTION_SPACE_CREATE_INFO,
            next: std::ptr::null(),
            action,
            subaction_path,
            pose_in_action_space: XrPosef::IDENTITY,
        };
        let mut sp = XR_NULL_HANDLE;
        check_xr("xrCreateActionSpace", unsafe {
            (self.procs()?.create_action_space)(s, &info, &mut sp)
        })?;
        Ok(sp)
    }
    fn sync_actions(&mut self, s: XrSession, action_set: XrActionSet) -> Result<(), OpenXrError> {
        let active = XrActiveActionSet {
            action_set,
            subaction_path: XR_NULL_PATH,
        };
        let info = XrActionsSyncInfo {
            ty: XR_TYPE_ACTIONS_SYNC_INFO,
            next: std::ptr::null(),
            count_active_action_sets: 1,
            active_action_sets: &active,
        };
        check_xr("xrSyncActions", unsafe {
            (self.procs()?.sync_actions)(s, &info)
        })
    }
    fn get_action_state_boolean(
        &self,
        s: XrSession,
        a: XrAction,
        p: XrPath,
    ) -> Result<bool, OpenXrError> {
        let info = action_get_info(a, p);
        let mut st = XrActionStateBoolean {
            ty: XR_TYPE_ACTION_STATE_BOOLEAN,
            next: std::ptr::null_mut(),
            current_state: XR_FALSE,
            changed_since_last_sync: XR_FALSE,
            last_change_time: 0,
            is_active: XR_FALSE,
        };
        check_xr("xrGetActionStateBoolean", unsafe {
            (self.procs()?.get_action_bool)(s, &info, &mut st)
        })?;
        Ok(st.is_active != XR_FALSE && st.current_state != XR_FALSE)
    }
    fn get_action_state_float(
        &self,
        s: XrSession,
        a: XrAction,
        p: XrPath,
    ) -> Result<f32, OpenXrError> {
        let info = action_get_info(a, p);
        let mut st = XrActionStateFloat {
            ty: XR_TYPE_ACTION_STATE_FLOAT,
            next: std::ptr::null_mut(),
            current_state: 0.0,
            changed_since_last_sync: XR_FALSE,
            last_change_time: 0,
            is_active: XR_FALSE,
        };
        check_xr("xrGetActionStateFloat", unsafe {
            (self.procs()?.get_action_float)(s, &info, &mut st)
        })?;
        Ok(if st.is_active != XR_FALSE {
            st.current_state
        } else {
            0.0
        })
    }
    fn get_action_state_vector2f(
        &self,
        s: XrSession,
        a: XrAction,
        p: XrPath,
    ) -> Result<(f32, f32), OpenXrError> {
        let info = action_get_info(a, p);
        let mut st = XrActionStateVector2f {
            ty: XR_TYPE_ACTION_STATE_VECTOR2F,
            next: std::ptr::null_mut(),
            current_state: XrVector2f::default(),
            changed_since_last_sync: XR_FALSE,
            last_change_time: 0,
            is_active: XR_FALSE,
        };
        check_xr("xrGetActionStateVector2f", unsafe {
            (self.procs()?.get_action_vec2)(s, &info, &mut st)
        })?;
        Ok(if st.is_active != XR_FALSE {
            (st.current_state.x, st.current_state.y)
        } else {
            (0.0, 0.0)
        })
    }
    fn locate_space(
        &self,
        sp: XrSpace,
        base: XrSpace,
        time: XrTime,
    ) -> Result<Option<XrPosef>, OpenXrError> {
        let mut loc = XrSpaceLocation {
            ty: XR_TYPE_SPACE_LOCATION,
            next: std::ptr::null_mut(),
            location_flags: 0,
            pose: XrPosef::IDENTITY,
        };
        check_xr("xrLocateSpace", unsafe {
            (self.procs()?.locate_space)(sp, base, time, &mut loc)
        })?;
        let ok = (loc.location_flags & XR_SPACE_LOCATION_ORIENTATION_VALID_BIT) != 0
            && (loc.location_flags & XR_SPACE_LOCATION_POSITION_VALID_BIT) != 0;
        Ok(ok.then_some(loc.pose))
    }
    fn end_frame(
        &mut self,
        s: XrSession,
        display_time: XrTime,
        blend_mode: BlendMode,
        underlay: Option<*const XrCompositionLayerBaseHeader>,
        layers: &[&ScreenLayer],
    ) -> Result<(), OpenXrError> {
        let mut headers = [std::ptr::null(); 4];
        let mut count = 0usize;
        if let Some(u) = underlay {
            headers[count] = u;
            count += 1;
        }
        for l in layers {
            if count < headers.len() {
                headers[count] = l.as_base_header();
                count += 1;
            }
        }
        debug_assert!(count as u32 <= XR_MIN_COMPOSITION_LAYERS_SUPPORTED);
        let info = XrFrameEndInfo {
            ty: XR_TYPE_FRAME_END_INFO,
            next: std::ptr::null(),
            display_time,
            environment_blend_mode: blend_mode.xr_environment_blend_mode(),
            layer_count: count as u32,
            layers: if count == 0 {
                std::ptr::null()
            } else {
                headers.as_ptr()
            },
        };
        check_xr("xrEndFrame", unsafe { (self.procs()?.end_frame)(s, &info) })
    }
}

fn check_xr(op: &'static str, res: XrResult) -> Result<(), OpenXrError> {
    if xr_succeeded(res) {
        Ok(())
    } else {
        Err(OpenXrError::XrCallFailed(op, res))
    }
}

#[cfg(unix)]
mod unix_dl {
    use std::ffi::{CStr, c_char, c_int, c_void};
    pub const RTLD_NOW: c_int = 2;
    unsafe extern "C" {
        pub fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlclose(handle: *mut c_void) -> c_int;
        fn dlerror() -> *const c_char;
    }
    pub fn last_error() -> String {
        let ptr = unsafe { dlerror() };
        if ptr.is_null() {
            "unknown dlopen error".into()
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_loader_errors_and_host_khronos_loader_smoke_works() {
        assert!(matches!(
            DynamicOpenXrRuntime::open("libnightjar_nonexistent_openxr_loader.so"),
            Err(OpenXrError::LoaderUnavailable(_))
        ));
        #[cfg(unix)]
        if std::path::Path::new("/usr/lib/libopenxr_loader.so").exists() {
            let rt = DynamicOpenXrRuntime::open("/usr/lib/libopenxr_loader.so").unwrap();
            if let Err(OpenXrError::XrCallFailed(_, code)) = rt.enumerate_instance_extensions() {
                assert!(code < 0);
            }
        }
    }
}
