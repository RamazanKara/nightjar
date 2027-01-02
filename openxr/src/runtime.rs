//! OpenXR runtime abstraction and dynamic `libopenxr_loader.so` loader.
//!
//! Loading `libopenxr_loader.so` at runtime mirrors `nightjar-webos`: the crate builds and runs
//! unit tests on any host without bundling vendor SDK headers or linking a platform loader.

use crate::abi::*;
use crate::screen::{BlendMode, ScreenLayer};
use std::ffi::{CString, c_char, c_void};
use std::fmt;

/// Errors surfaced by the OpenXR loader or runtime.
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
            Self::LoaderUnavailable(msg) => write!(f, "OpenXR loader unavailable: {msg}"),
            Self::SymbolMissing(sym) => write!(f, "OpenXR symbol missing: {sym}"),
            Self::ExtensionMissing(ext) => write!(f, "required OpenXR extension absent: {ext}"),
            Self::InvalidConfig(msg) => write!(f, "invalid OpenXR configuration: {msg}"),
            Self::XrCallFailed(op, code) => write!(f, "{op} failed with XrResult({code})"),
            Self::NullSurface => write!(f, "OpenXR returned a null Android Surface"),
        }
    }
}

impl std::error::Error for OpenXrError {}

/// Abstraction over OpenXR calls used by [`crate::session::OpenXrScreenSession`].
///
/// Implemented by [`DynamicOpenXrRuntime`] for real headsets and by an in-memory fake runtime
/// in unit tests.
pub trait OpenXrRuntime {
    fn initialize_loader_android(
        &mut self,
        application_vm: *mut c_void,
        application_context: *mut c_void,
    ) -> Result<(), OpenXrError>;

    fn enumerate_instance_extensions(&self) -> Result<Vec<String>, OpenXrError>;

    fn create_instance(
        &mut self,
        app_name: &str,
        extensions: &[&str],
        android_vm_and_activity: Option<(*mut c_void, *mut c_void)>,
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
        fb_surface_flags: Option<XrAndroidSurfaceSwapchainFlagsFB>,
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

    fn end_frame(
        &mut self,
        session: XrSession,
        display_time: XrTime,
        blend_mode: BlendMode,
        underlay: Option<*const XrCompositionLayerBaseHeader>,
        layers: &[&ScreenLayer],
    ) -> Result<(), OpenXrError>;
}

struct InstanceProcs {
    destroy_instance: PfnXrDestroyInstance,
    get_instance_properties: PfnXrGetInstanceProperties,
    get_system: PfnXrGetSystem,
    get_gles_requirements: Option<PfnXrGetOpenGLESGraphicsRequirementsKHR>,
    enumerate_environment_blend_modes: PfnXrEnumerateEnvironmentBlendModes,
    create_session: PfnXrCreateSession,
    destroy_session: PfnXrDestroySession,
    begin_session: PfnXrBeginSession,
    end_session: PfnXrEndSession,
    create_reference_space: PfnXrCreateReferenceSpace,
    destroy_space: PfnXrDestroySpace,
    create_swapchain_android_surface: Option<PfnXrCreateSwapchainAndroidSurfaceKHR>,
    enumerate_swapchain_formats: PfnXrEnumerateSwapchainFormats,
    create_swapchain: PfnXrCreateSwapchain,
    enumerate_swapchain_images: PfnXrEnumerateSwapchainImages,
    acquire_swapchain_image: PfnXrAcquireSwapchainImage,
    wait_swapchain_image: PfnXrWaitSwapchainImage,
    release_swapchain_image: PfnXrReleaseSwapchainImage,
    destroy_swapchain: PfnXrDestroySwapchain,
    poll_event: PfnXrPollEvent,
    wait_frame: PfnXrWaitFrame,
    begin_frame: PfnXrBeginFrame,
    end_frame: PfnXrEndFrame,
    enumerate_display_refresh_rates: Option<PfnXrEnumerateDisplayRefreshRatesFB>,
    get_display_refresh_rate: Option<PfnXrGetDisplayRefreshRateFB>,
    request_display_refresh_rate: Option<PfnXrRequestDisplayRefreshRateFB>,
    create_passthrough_fb: Option<PfnXrCreatePassthroughFB>,
    destroy_passthrough_fb: Option<PfnXrDestroyPassthroughFB>,
    passthrough_start_fb: Option<PfnXrPassthroughStartFB>,
    passthrough_pause_fb: Option<PfnXrPassthroughPauseFB>,
    create_passthrough_layer_fb: Option<PfnXrCreatePassthroughLayerFB>,
    destroy_passthrough_layer_fb: Option<PfnXrDestroyPassthroughLayerFB>,
}

/// Runtime-loaded OpenXR client using `libopenxr_loader.so`.
pub struct DynamicOpenXrRuntime {
    lib_handle: *mut c_void,
    get_instance_proc_addr: PfnXrGetInstanceProcAddr,
    procs: Option<InstanceProcs>,
}

// OpenXR handles and loader library handles are used from the owning session thread.
unsafe impl Send for DynamicOpenXrRuntime {}

impl DynamicOpenXrRuntime {
    /// Default Khronos Android / Linux OpenXR loader library name.
    pub const DEFAULT_LIBRARY_NAME: &'static str = "libopenxr_loader.so";

    /// Loads `libopenxr_loader.so` (or a custom path) and resolves `xrGetInstanceProcAddr`.
    pub fn open(library_name: &str) -> Result<Self, OpenXrError> {
        #[cfg(unix)]
        {
            let c_name = CString::new(library_name)
                .map_err(|_| OpenXrError::InvalidConfig("library name contains NUL"))?;
            // SAFETY: c_name is a valid NUL-terminated C string.
            let handle = unsafe { unix_dl::dlopen(c_name.as_ptr(), unix_dl::RTLD_NOW) };
            if handle.is_null() {
                return Err(OpenXrError::LoaderUnavailable(unix_dl::last_error()));
            }
            let sym_name = c"xrGetInstanceProcAddr";
            // SAFETY: handle is a valid dlopen handle and sym_name is NUL-terminated.
            let raw_sym = unsafe { unix_dl::dlsym(handle, sym_name.as_ptr()) };
            if raw_sym.is_null() {
                // SAFETY: handle is valid and being closed on error.
                unsafe {
                    unix_dl::dlclose(handle);
                }
                return Err(OpenXrError::SymbolMissing("xrGetInstanceProcAddr"));
            }
            // SAFETY: Khronos OpenXR ABI guarantees xrGetInstanceProcAddr matches PfnXrGetInstanceProcAddr.
            let get_instance_proc_addr: PfnXrGetInstanceProcAddr =
                unsafe { std::mem::transmute(raw_sym) };
            Ok(Self {
                lib_handle: handle,
                get_instance_proc_addr,
                procs: None,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = library_name;
            Err(OpenXrError::LoaderUnavailable(
                "dynamic OpenXR loader is only wired for Unix/Android targets".into(),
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
        // SAFETY: caller guarantees `instance` is valid (or XR_NULL_HANDLE for global procs).
        let res = unsafe { (self.get_instance_proc_addr)(instance, c_name.as_ptr(), &mut func) };
        if !xr_succeeded(res) {
            return Err(OpenXrError::XrCallFailed(name, res));
        }
        let Some(ptr) = func else {
            return Err(OpenXrError::SymbolMissing(name));
        };
        // SAFETY: caller supplies the exact OpenXR function pointer type matching `name`.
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
        #[cfg(unix)]
        if !self.lib_handle.is_null() {
            // SAFETY: lib_handle was opened with dlopen and has not been closed yet.
            unsafe {
                unix_dl::dlclose(self.lib_handle);
            }
            self.lib_handle = std::ptr::null_mut();
        }
    }
}

impl OpenXrRuntime for DynamicOpenXrRuntime {
    fn initialize_loader_android(
        &mut self,
        application_vm: *mut c_void,
        application_context: *mut c_void,
    ) -> Result<(), OpenXrError> {
        // SAFETY: xrInitializeLoaderKHR is a global OpenXR function queried with XR_NULL_HANDLE.
        let init_fn: PfnXrInitializeLoaderKHR =
            unsafe { self.load_proc(XR_NULL_HANDLE, "xrInitializeLoaderKHR")? };
        let info = XrLoaderInitInfoAndroidKHR {
            ty: XR_TYPE_LOADER_INIT_INFO_ANDROID_KHR,
            next: std::ptr::null(),
            application_vm,
            application_context,
        };
        // SAFETY: info begins with XrLoaderInitInfoBaseHeaderKHR as required by OpenXR.
        let res = unsafe { init_fn((&info as *const XrLoaderInitInfoAndroidKHR).cast()) };
        check_xr("xrInitializeLoaderKHR", res)
    }

    fn enumerate_instance_extensions(&self) -> Result<Vec<String>, OpenXrError> {
        // SAFETY: xrEnumerateInstanceExtensionProperties is a global OpenXR function.
        let enum_fn: PfnXrEnumerateInstanceExtensionProperties =
            unsafe { self.load_proc(XR_NULL_HANDLE, "xrEnumerateInstanceExtensionProperties")? };
        let mut count = 0u32;
        // SAFETY: two-call OpenXR enumeration idiom with null output buffer first.
        let res = unsafe { enum_fn(std::ptr::null(), 0, &mut count, std::ptr::null_mut()) };
        check_xr("xrEnumerateInstanceExtensionProperties(count)", res)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut props = vec![XrExtensionProperties::empty(); count as usize];
        // SAFETY: props has `count` initialized XrExtensionProperties slots.
        let res = unsafe { enum_fn(std::ptr::null(), count, &mut count, props.as_mut_ptr()) };
        check_xr("xrEnumerateInstanceExtensionProperties(list)", res)?;
        props.truncate(count as usize);
        Ok(props
            .iter()
            .map(|p| read_cstr_buf(&p.extension_name))
            .collect())
    }

    fn create_instance(
        &mut self,
        app_name: &str,
        extensions: &[&str],
        android_vm_and_activity: Option<(*mut c_void, *mut c_void)>,
    ) -> Result<XrInstance, OpenXrError> {
        // SAFETY: xrCreateInstance is a global OpenXR function.
        let create_fn: PfnXrCreateInstance =
            unsafe { self.load_proc(XR_NULL_HANDLE, "xrCreateInstance")? };
        let ext_cstrings: Vec<CString> = extensions
            .iter()
            .map(|e| CString::new(*e).map_err(|_| OpenXrError::InvalidConfig("extension NUL")))
            .collect::<Result<_, _>>()?;
        let ext_ptrs: Vec<*const c_char> = ext_cstrings.iter().map(|s| s.as_ptr()).collect();

        let android_info =
            android_vm_and_activity.map(|(vm, activity)| XrInstanceCreateInfoAndroidKHR {
                ty: XR_TYPE_INSTANCE_CREATE_INFO_ANDROID_KHR,
                next: std::ptr::null(),
                application_vm: vm,
                application_activity: activity,
            });
        let next = android_info
            .as_ref()
            .map_or(std::ptr::null(), |info| std::ptr::from_ref(info).cast());

        let create_info = XrInstanceCreateInfo {
            ty: XR_TYPE_INSTANCE_CREATE_INFO,
            next,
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
        // SAFETY: create_info and its chained pointers stay alive for the duration of the call.
        let res = unsafe { create_fn(&create_info, &mut instance) };
        check_xr("xrCreateInstance", res)?;

        // Resolve instance-scoped entry points right away so later calls never re-query.
        // SAFETY: instance was just created by xrCreateInstance.
        let procs = unsafe {
            InstanceProcs {
                destroy_instance: self.load_proc(instance, "xrDestroyInstance")?,
                get_instance_properties: self.load_proc(instance, "xrGetInstanceProperties")?,
                get_system: self.load_proc(instance, "xrGetSystem")?,
                get_gles_requirements: self
                    .load_proc(instance, "xrGetOpenGLESGraphicsRequirementsKHR")
                    .ok(),
                enumerate_environment_blend_modes: self
                    .load_proc(instance, "xrEnumerateEnvironmentBlendModes")?,
                create_session: self.load_proc(instance, "xrCreateSession")?,
                destroy_session: self.load_proc(instance, "xrDestroySession")?,
                begin_session: self.load_proc(instance, "xrBeginSession")?,
                end_session: self.load_proc(instance, "xrEndSession")?,
                create_reference_space: self.load_proc(instance, "xrCreateReferenceSpace")?,
                destroy_space: self.load_proc(instance, "xrDestroySpace")?,
                create_swapchain_android_surface: self
                    .load_proc(instance, "xrCreateSwapchainAndroidSurfaceKHR")
                    .ok(),
                enumerate_swapchain_formats: self
                    .load_proc(instance, "xrEnumerateSwapchainFormats")?,
                create_swapchain: self.load_proc(instance, "xrCreateSwapchain")?,
                enumerate_swapchain_images: self
                    .load_proc(instance, "xrEnumerateSwapchainImages")?,
                acquire_swapchain_image: self.load_proc(instance, "xrAcquireSwapchainImage")?,
                wait_swapchain_image: self.load_proc(instance, "xrWaitSwapchainImage")?,
                release_swapchain_image: self.load_proc(instance, "xrReleaseSwapchainImage")?,
                destroy_swapchain: self.load_proc(instance, "xrDestroySwapchain")?,
                poll_event: self.load_proc(instance, "xrPollEvent")?,
                wait_frame: self.load_proc(instance, "xrWaitFrame")?,
                begin_frame: self.load_proc(instance, "xrBeginFrame")?,
                end_frame: self.load_proc(instance, "xrEndFrame")?,
                enumerate_display_refresh_rates: self
                    .load_proc(instance, "xrEnumerateDisplayRefreshRatesFB")
                    .ok(),
                get_display_refresh_rate: self
                    .load_proc(instance, "xrGetDisplayRefreshRateFB")
                    .ok(),
                request_display_refresh_rate: self
                    .load_proc(instance, "xrRequestDisplayRefreshRateFB")
                    .ok(),
                create_passthrough_fb: self.load_proc(instance, "xrCreatePassthroughFB").ok(),
                destroy_passthrough_fb: self.load_proc(instance, "xrDestroyPassthroughFB").ok(),
                passthrough_start_fb: self.load_proc(instance, "xrPassthroughStartFB").ok(),
                passthrough_pause_fb: self.load_proc(instance, "xrPassthroughPauseFB").ok(),
                create_passthrough_layer_fb: self
                    .load_proc(instance, "xrCreatePassthroughLayerFB")
                    .ok(),
                destroy_passthrough_layer_fb: self
                    .load_proc(instance, "xrDestroyPassthroughLayerFB")
                    .ok(),
            }
        };
        self.procs = Some(procs);
        Ok(instance)
    }

    fn destroy_instance(&mut self, instance: XrInstance) {
        if let Some(procs) = self.procs.take() {
            // SAFETY: instance is owned and destroyed once.
            unsafe {
                let _ = (procs.destroy_instance)(instance);
            }
        }
    }

    fn get_instance_properties(
        &self,
        instance: XrInstance,
    ) -> Result<(String, XrVersion), OpenXrError> {
        let procs = self.procs()?;
        let mut props = XrInstanceProperties::empty();
        // SAFETY: instance is valid and props is zero-initialized with XR_TYPE_INSTANCE_PROPERTIES.
        let res = unsafe { (procs.get_instance_properties)(instance, &mut props) };
        check_xr("xrGetInstanceProperties", res)?;
        Ok((read_cstr_buf(&props.runtime_name), props.runtime_version))
    }

    fn get_hmd_system(&self, instance: XrInstance) -> Result<XrSystemId, OpenXrError> {
        let procs = self.procs()?;
        let info = XrSystemGetInfo {
            ty: XR_TYPE_SYSTEM_GET_INFO,
            next: std::ptr::null(),
            form_factor: XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY,
        };
        let mut system_id = XR_NULL_SYSTEM_ID;
        // SAFETY: instance is valid and info is properly typed.
        let res = unsafe { (procs.get_system)(instance, &info, &mut system_id) };
        check_xr("xrGetSystem", res)?;
        Ok(system_id)
    }

    fn get_gles_graphics_requirements(
        &self,
        instance: XrInstance,
        system_id: XrSystemId,
    ) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let req_fn = procs
            .get_gles_requirements
            .ok_or(OpenXrError::SymbolMissing(
                "xrGetOpenGLESGraphicsRequirementsKHR",
            ))?;
        let mut reqs = XrGraphicsRequirementsOpenGLESKHR {
            ty: XR_TYPE_GRAPHICS_REQUIREMENTS_OPENGL_ES_KHR,
            next: std::ptr::null_mut(),
            min_api_version_supported: 0,
            max_api_version_supported: 0,
        };
        // SAFETY: required by OpenXR spec before xrCreateSession with GLES binding.
        let res = unsafe { req_fn(instance, system_id, &mut reqs) };
        check_xr("xrGetOpenGLESGraphicsRequirementsKHR", res)
    }

    fn enumerate_environment_blend_modes(
        &self,
        instance: XrInstance,
        system_id: XrSystemId,
    ) -> Result<Vec<i32>, OpenXrError> {
        let procs = self.procs()?;
        let mut count = 0u32;
        // SAFETY: two-call OpenXR enumeration idiom.
        let res = unsafe {
            (procs.enumerate_environment_blend_modes)(
                instance,
                system_id,
                XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO,
                0,
                &mut count,
                std::ptr::null_mut(),
            )
        };
        check_xr("xrEnumerateEnvironmentBlendModes(count)", res)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut modes = vec![0i32; count as usize];
        // SAFETY: modes has `count` slots.
        let res = unsafe {
            (procs.enumerate_environment_blend_modes)(
                instance,
                system_id,
                XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO,
                count,
                &mut count,
                modes.as_mut_ptr(),
            )
        };
        check_xr("xrEnumerateEnvironmentBlendModes(list)", res)?;
        modes.truncate(count as usize);
        Ok(modes)
    }

    fn create_session(
        &mut self,
        instance: XrInstance,
        system_id: XrSystemId,
        graphics_binding_next: *const c_void,
    ) -> Result<XrSession, OpenXrError> {
        let procs = self.procs()?;
        let info = XrSessionCreateInfo {
            ty: XR_TYPE_SESSION_CREATE_INFO,
            next: graphics_binding_next,
            create_flags: 0,
            system_id,
        };
        let mut session = XR_NULL_HANDLE;
        // SAFETY: caller ensures graphics_binding_next is null or points to a valid XR graphics binding.
        let res = unsafe { (procs.create_session)(instance, &info, &mut session) };
        check_xr("xrCreateSession", res)?;
        Ok(session)
    }

    fn destroy_session(&mut self, session: XrSession) {
        if let Ok(procs) = self.procs() {
            // SAFETY: session is owned and destroyed once.
            unsafe {
                let _ = (procs.destroy_session)(session);
            }
        }
    }

    fn begin_session(&mut self, session: XrSession) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let info = XrSessionBeginInfo {
            ty: XR_TYPE_SESSION_BEGIN_INFO,
            next: std::ptr::null(),
            primary_view_configuration_type: XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO,
        };
        // SAFETY: session is valid.
        let res = unsafe { (procs.begin_session)(session, &info) };
        check_xr("xrBeginSession", res)
    }

    fn end_session(&mut self, session: XrSession) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        // SAFETY: session is valid.
        let res = unsafe { (procs.end_session)(session) };
        check_xr("xrEndSession", res)
    }

    fn create_reference_space(
        &mut self,
        session: XrSession,
        space_type: i32,
    ) -> Result<XrSpace, OpenXrError> {
        let procs = self.procs()?;
        let info = XrReferenceSpaceCreateInfo {
            ty: XR_TYPE_REFERENCE_SPACE_CREATE_INFO,
            next: std::ptr::null(),
            reference_space_type: space_type,
            pose_in_reference_space: XrPosef::IDENTITY,
        };
        let mut space = XR_NULL_HANDLE;
        // SAFETY: session is valid.
        let res = unsafe { (procs.create_reference_space)(session, &info, &mut space) };
        check_xr("xrCreateReferenceSpace", res)?;
        Ok(space)
    }

    fn destroy_space(&mut self, space: XrSpace) {
        if let Ok(procs) = self.procs() {
            // SAFETY: space is owned and destroyed once.
            unsafe {
                let _ = (procs.destroy_space)(space);
            }
        }
    }

    fn create_android_surface_swapchain(
        &mut self,
        session: XrSession,
        width: u32,
        height: u32,
        fb_surface_flags: Option<XrAndroidSurfaceSwapchainFlagsFB>,
    ) -> Result<(XrSwapchain, *mut c_void), OpenXrError> {
        let procs = self.procs()?;
        let create_fn =
            procs
                .create_swapchain_android_surface
                .ok_or(OpenXrError::SymbolMissing(
                    "xrCreateSwapchainAndroidSurfaceKHR",
                ))?;
        let fb_info = fb_surface_flags.map(|create_flags| XrAndroidSurfaceSwapchainCreateInfoFB {
            ty: XR_TYPE_ANDROID_SURFACE_SWAPCHAIN_CREATE_INFO_FB,
            next: std::ptr::null(),
            create_flags,
        });
        // Per Khronos XR_KHR_android_surface_swapchain valid usage, format, sampleCount,
        // faceCount, arraySize, and mipCount MUST be 0.
        let info = XrSwapchainCreateInfo {
            ty: XR_TYPE_SWAPCHAIN_CREATE_INFO,
            next: fb_info
                .as_ref()
                .map_or(std::ptr::null(), |f| std::ptr::from_ref(f).cast()),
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
        let mut swapchain = XR_NULL_HANDLE;
        let mut surface: *mut c_void = std::ptr::null_mut();
        // SAFETY: session is valid and info matches XR_KHR_android_surface_swapchain requirements.
        let res = unsafe { create_fn(session, &info, &mut swapchain, &mut surface) };
        check_xr("xrCreateSwapchainAndroidSurfaceKHR", res)?;
        if surface.is_null() {
            // SAFETY: avoid leaking the swapchain if runtime returned a null Surface.
            unsafe {
                let _ = (procs.destroy_swapchain)(swapchain);
            }
            return Err(OpenXrError::NullSurface);
        }
        Ok((swapchain, surface))
    }

    fn enumerate_swapchain_formats(&self, session: XrSession) -> Result<Vec<i64>, OpenXrError> {
        let procs = self.procs()?;
        let mut count = 0u32;
        // SAFETY: two-call OpenXR enumeration idiom.
        let res = unsafe {
            (procs.enumerate_swapchain_formats)(session, 0, &mut count, std::ptr::null_mut())
        };
        check_xr("xrEnumerateSwapchainFormats(count)", res)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut formats = vec![0i64; count as usize];
        // SAFETY: formats has `count` slots.
        let res = unsafe {
            (procs.enumerate_swapchain_formats)(session, count, &mut count, formats.as_mut_ptr())
        };
        check_xr("xrEnumerateSwapchainFormats(list)", res)?;
        formats.truncate(count as usize);
        Ok(formats)
    }

    fn create_gles_swapchain(
        &mut self,
        session: XrSession,
        width: u32,
        height: u32,
        format: i64,
    ) -> Result<XrSwapchain, OpenXrError> {
        let procs = self.procs()?;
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
        let mut swapchain = XR_NULL_HANDLE;
        // SAFETY: session is valid and info matches standard 2D GLES swapchain creation.
        let res = unsafe { (procs.create_swapchain)(session, &info, &mut swapchain) };
        check_xr("xrCreateSwapchain", res)?;
        Ok(swapchain)
    }

    fn enumerate_gles_swapchain_images(
        &self,
        swapchain: XrSwapchain,
    ) -> Result<Vec<u32>, OpenXrError> {
        let procs = self.procs()?;
        let mut count = 0u32;
        // SAFETY: two-call OpenXR enumeration idiom.
        let res = unsafe {
            (procs.enumerate_swapchain_images)(swapchain, 0, &mut count, std::ptr::null_mut())
        };
        check_xr("xrEnumerateSwapchainImages(count)", res)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut images = vec![
            XrSwapchainImageOpenGLESKHR {
                ty: XR_TYPE_SWAPCHAIN_IMAGE_OPENGL_ES_KHR,
                next: std::ptr::null_mut(),
                image: 0,
            };
            count as usize
        ];
        // SAFETY: XrSwapchainImageOpenGLESKHR begins with XrSwapchainImageBaseHeader.
        let res = unsafe {
            (procs.enumerate_swapchain_images)(
                swapchain,
                count,
                &mut count,
                images.as_mut_ptr().cast(),
            )
        };
        check_xr("xrEnumerateSwapchainImages(list)", res)?;
        images.truncate(count as usize);
        Ok(images.iter().map(|img| img.image).collect())
    }

    fn acquire_swapchain_image(&mut self, swapchain: XrSwapchain) -> Result<u32, OpenXrError> {
        let procs = self.procs()?;
        let info = XrSwapchainImageAcquireInfo {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO,
            next: std::ptr::null(),
        };
        let mut index = 0u32;
        // SAFETY: swapchain is valid.
        let res = unsafe { (procs.acquire_swapchain_image)(swapchain, &info, &mut index) };
        check_xr("xrAcquireSwapchainImage", res)?;
        Ok(index)
    }

    fn wait_swapchain_image(&mut self, swapchain: XrSwapchain) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let info = XrSwapchainImageWaitInfo {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO,
            next: std::ptr::null(),
            timeout: XR_INFINITE_DURATION,
        };
        // SAFETY: swapchain is valid and image was acquired.
        let res = unsafe { (procs.wait_swapchain_image)(swapchain, &info) };
        check_xr("xrWaitSwapchainImage", res)
    }

    fn release_swapchain_image(&mut self, swapchain: XrSwapchain) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let info = XrSwapchainImageReleaseInfo {
            ty: XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO,
            next: std::ptr::null(),
        };
        // SAFETY: swapchain is valid and image was acquired.
        let res = unsafe { (procs.release_swapchain_image)(swapchain, &info) };
        check_xr("xrReleaseSwapchainImage", res)
    }

    fn destroy_swapchain(&mut self, swapchain: XrSwapchain) {
        if let Ok(procs) = self.procs() {
            // SAFETY: swapchain is owned and destroyed once.
            unsafe {
                let _ = (procs.destroy_swapchain)(swapchain);
            }
        }
    }

    fn poll_event(
        &mut self,
        instance: XrInstance,
    ) -> Result<Option<XrEventDataBuffer>, OpenXrError> {
        let procs = self.procs()?;
        let mut buf = XrEventDataBuffer::empty();
        // SAFETY: instance is valid and buf.ty is XR_TYPE_EVENT_DATA_BUFFER.
        let res = unsafe { (procs.poll_event)(instance, &mut buf) };
        if res == XR_EVENT_UNAVAILABLE {
            return Ok(None);
        }
        check_xr("xrPollEvent", res)?;
        Ok(Some(buf))
    }

    fn wait_frame(&mut self, session: XrSession) -> Result<XrFrameState, OpenXrError> {
        let procs = self.procs()?;
        let wait_info = XrFrameWaitInfo {
            ty: XR_TYPE_FRAME_WAIT_INFO,
            next: std::ptr::null(),
        };
        let mut state = XrFrameState {
            ty: XR_TYPE_FRAME_STATE,
            next: std::ptr::null_mut(),
            predicted_display_time: 0,
            predicted_display_period: 0,
            should_render: XR_FALSE,
        };
        // SAFETY: session is valid and structs are properly initialized.
        let res = unsafe { (procs.wait_frame)(session, &wait_info, &mut state) };
        check_xr("xrWaitFrame", res)?;
        Ok(state)
    }

    fn begin_frame(&mut self, session: XrSession) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let info = XrFrameBeginInfo {
            ty: XR_TYPE_FRAME_BEGIN_INFO,
            next: std::ptr::null(),
        };
        // SAFETY: session is valid.
        let res = unsafe { (procs.begin_frame)(session, &info) };
        check_xr("xrBeginFrame", res)
    }

    fn enumerate_display_refresh_rates(&self, session: XrSession) -> Result<Vec<f32>, OpenXrError> {
        let procs = self.procs()?;
        let Some(enum_fn) = procs.enumerate_display_refresh_rates else {
            return Ok(Vec::new());
        };
        let mut count = 0u32;
        // SAFETY: two-call OpenXR enumeration idiom.
        let res = unsafe { enum_fn(session, 0, &mut count, std::ptr::null_mut()) };
        check_xr("xrEnumerateDisplayRefreshRatesFB(count)", res)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut rates = vec![0.0f32; count as usize];
        // SAFETY: rates has `count` slots.
        let res = unsafe { enum_fn(session, count, &mut count, rates.as_mut_ptr()) };
        check_xr("xrEnumerateDisplayRefreshRatesFB(list)", res)?;
        rates.truncate(count as usize);
        Ok(rates)
    }

    fn get_display_refresh_rate(&self, session: XrSession) -> Result<f32, OpenXrError> {
        let procs = self.procs()?;
        let get_fn = procs
            .get_display_refresh_rate
            .ok_or(OpenXrError::SymbolMissing("xrGetDisplayRefreshRateFB"))?;
        let mut hz = 0.0f32;
        // SAFETY: session is valid.
        let res = unsafe { get_fn(session, &mut hz) };
        check_xr("xrGetDisplayRefreshRateFB", res)?;
        Ok(hz)
    }

    fn request_display_refresh_rate(
        &mut self,
        session: XrSession,
        refresh_rate: f32,
    ) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let req_fn = procs
            .request_display_refresh_rate
            .ok_or(OpenXrError::SymbolMissing("xrRequestDisplayRefreshRateFB"))?;
        // SAFETY: session is valid.
        let res = unsafe { req_fn(session, refresh_rate) };
        check_xr("xrRequestDisplayRefreshRateFB", res)
    }

    fn create_passthrough_fb(
        &mut self,
        session: XrSession,
    ) -> Result<(XrPassthroughFB, XrPassthroughLayerFB), OpenXrError> {
        let procs = self.procs()?;
        let create_pt = procs
            .create_passthrough_fb
            .ok_or(OpenXrError::SymbolMissing("xrCreatePassthroughFB"))?;
        let create_layer = procs
            .create_passthrough_layer_fb
            .ok_or(OpenXrError::SymbolMissing("xrCreatePassthroughLayerFB"))?;
        let destroy_pt = procs.destroy_passthrough_fb;

        let pt_info = XrPassthroughCreateInfoFB {
            ty: XR_TYPE_PASSTHROUGH_CREATE_INFO_FB,
            next: std::ptr::null(),
            flags: XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB,
        };
        let mut pt = XR_NULL_HANDLE;
        // SAFETY: session is valid and pt_info follows XR_FB_passthrough.
        let res = unsafe { create_pt(session, &pt_info, &mut pt) };
        check_xr("xrCreatePassthroughFB", res)?;

        let layer_info = XrPassthroughLayerCreateInfoFB {
            ty: XR_TYPE_PASSTHROUGH_LAYER_CREATE_INFO_FB,
            next: std::ptr::null(),
            passthrough: pt,
            flags: XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB,
            purpose: XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB,
        };
        let mut layer = XR_NULL_HANDLE;
        // SAFETY: session and pt are valid.
        let res = unsafe { create_layer(session, &layer_info, &mut layer) };
        if let Err(err) = check_xr("xrCreatePassthroughLayerFB", res) {
            if let Some(destroy) = destroy_pt {
                // SAFETY: clean up pt on layer creation error.
                unsafe {
                    let _ = destroy(pt);
                }
            }
            return Err(err);
        }
        Ok((pt, layer))
    }

    fn start_passthrough_fb(&mut self, passthrough: XrPassthroughFB) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let start_fn = procs
            .passthrough_start_fb
            .ok_or(OpenXrError::SymbolMissing("xrPassthroughStartFB"))?;
        // SAFETY: passthrough is a valid handle.
        let res = unsafe { start_fn(passthrough) };
        check_xr("xrPassthroughStartFB", res)
    }

    fn pause_passthrough_fb(&mut self, passthrough: XrPassthroughFB) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let pause_fn = procs
            .passthrough_pause_fb
            .ok_or(OpenXrError::SymbolMissing("xrPassthroughPauseFB"))?;
        // SAFETY: passthrough is a valid handle.
        let res = unsafe { pause_fn(passthrough) };
        check_xr("xrPassthroughPauseFB", res)
    }

    fn destroy_passthrough_fb(
        &mut self,
        passthrough: XrPassthroughFB,
        layer: XrPassthroughLayerFB,
    ) {
        if let Ok(procs) = self.procs() {
            if layer != XR_NULL_HANDLE
                && let Some(destroy_layer) = procs.destroy_passthrough_layer_fb
            {
                // SAFETY: layer is destroyed before its parent passthrough handle.
                unsafe {
                    let _ = destroy_layer(layer);
                }
            }
            if passthrough != XR_NULL_HANDLE
                && let Some(destroy_pt) = procs.destroy_passthrough_fb
            {
                // SAFETY: passthrough is owned and destroyed once.
                unsafe {
                    let _ = destroy_pt(passthrough);
                }
            }
        }
    }

    fn end_frame(
        &mut self,
        session: XrSession,
        display_time: XrTime,
        blend_mode: BlendMode,
        underlay: Option<*const XrCompositionLayerBaseHeader>,
        layers: &[&ScreenLayer],
    ) -> Result<(), OpenXrError> {
        let procs = self.procs()?;
        let mut headers: [*const XrCompositionLayerBaseHeader; 4] = [std::ptr::null(); 4];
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
        // SAFETY: `underlay` and `layers` remain alive across xrEndFrame.
        let res = unsafe { (procs.end_frame)(session, &info) };
        check_xr("xrEndFrame", res)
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
        // SAFETY: dlerror returns either null or a valid NUL-terminated error string.
        let ptr = unsafe { dlerror() };
        if ptr.is_null() {
            "unknown dlopen error".to_string()
        } else {
            // SAFETY: non-null pointer from dlerror is a valid C string.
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
    fn opening_nonexistent_loader_reports_clean_error() {
        let err = DynamicOpenXrRuntime::open("libnightjar_nonexistent_openxr_loader.so")
            .err()
            .expect("missing loader should return an error");
        assert!(matches!(err, OpenXrError::LoaderUnavailable(_)));
    }

    #[cfg(unix)]
    #[test]
    fn host_khronos_loader_smoke_test_when_installed() {
        let path = "/usr/lib/libopenxr_loader.so";
        if !std::path::Path::new(path).exists() {
            return;
        }
        // Verifies dlopen + xrGetInstanceProcAddr + xrEnumerateInstanceExtensionProperties ABI
        // against the real Khronos loader on this PC without requiring a headset or GPU.
        let rt = DynamicOpenXrRuntime::open(path).expect("real Khronos loader should open");
        let res = rt.enumerate_instance_extensions();
        // Either succeeds (if a runtime like Monado is active) or returns a clean XrCallFailed
        // (typically XR_ERROR_RUNTIME_UNAVAILABLE = -51) without crashing or leaking.
        match res {
            Ok(_) => {}
            Err(OpenXrError::XrCallFailed(_, code)) => assert!(code < 0),
            Err(other) => panic!("unexpected loader error: {other}"),
        }
    }
}
