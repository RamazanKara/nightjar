//! Minimal Khronos OpenXR 1.0/1.1 C ABI definitions required for Android surface swapchains
//! and quad/cylinder composition layers.
//!
//! All numeric enum values, struct layouts, and extension names follow the Khronos OpenXR
//! specification (`openxr.h` / `openxr_platform.h`).

use std::ffi::{c_char, c_void};

pub type XrResult = i32;
pub type XrBool32 = u32;
pub type XrTime = i64;
pub type XrDuration = i64;
pub type XrVersion = u64;
pub type XrFlags64 = u64;
pub type XrStructureType = i32;

pub type XrInstance = u64;
pub type XrSystemId = u64;
pub type XrSession = u64;
pub type XrSpace = u64;
pub type XrSwapchain = u64;

pub type XrInstanceCreateFlags = XrFlags64;
pub type XrSessionCreateFlags = XrFlags64;
pub type XrSwapchainCreateFlags = XrFlags64;
pub type XrSwapchainUsageFlags = XrFlags64;
pub type XrCompositionLayerFlags = XrFlags64;

pub const XR_NULL_HANDLE: u64 = 0;
pub const XR_NULL_SYSTEM_ID: u64 = 0;
pub const XR_FALSE: XrBool32 = 0;
pub const XR_TRUE: XrBool32 = 1;

pub const XR_MAX_APPLICATION_NAME_SIZE: usize = 128;
pub const XR_MAX_ENGINE_NAME_SIZE: usize = 128;
pub const XR_MAX_EXTENSION_NAME_SIZE: usize = 128;
pub const XR_MAX_RUNTIME_NAME_SIZE: usize = 128;
pub const XR_INFINITE_DURATION: XrDuration = i64::MAX;
pub const XR_MIN_COMPOSITION_LAYERS_SUPPORTED: u32 = 16;
/// Preferred OpenGL ES swapchain format (`GL_SRGB8_ALPHA8`, matching `moonlight-android-xr` `xr_session.c:568`).
pub const GL_SRGB8_ALPHA8: i64 = 0x8C43;

pub type XrPassthroughFB = u64;
pub type XrPassthroughLayerFB = u64;
pub type XrPassthroughFlagsFB = XrFlags64;
pub type XrPassthroughLayerPurposeFB = i32;

pub const XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB: XrPassthroughFlagsFB = 0x0000_0001;
pub const XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB: XrPassthroughLayerPurposeFB = 0;

pub const fn xr_make_version(major: u16, minor: u16, patch: u32) -> XrVersion {
    ((major as u64 & 0xffff) << 48) | ((minor as u64 & 0xffff) << 32) | (patch as u64 & 0xffff_ffff)
}

pub const XR_API_VERSION_1_0: XrVersion = xr_make_version(1, 0, 0);

// Result codes.
pub const XR_SUCCESS: XrResult = 0;
pub const XR_SESSION_LOSS_PENDING: XrResult = 3;
pub const XR_EVENT_UNAVAILABLE: XrResult = 4;
pub const XR_FRAME_DISCARDED: XrResult = 9;
pub const XR_ERROR_VALIDATION_FAILURE: XrResult = -1;
pub const XR_ERROR_RUNTIME_FAILURE: XrResult = -2;
pub const XR_ERROR_FUNCTION_UNSUPPORTED: XrResult = -7;
pub const XR_ERROR_EXTENSION_NOT_PRESENT: XrResult = -9;
pub const XR_ERROR_LIMIT_REACHED: XrResult = -10;
pub const XR_ERROR_INSTANCE_LOST: XrResult = -13;
pub const XR_ERROR_SESSION_RUNNING: XrResult = -14;
pub const XR_ERROR_SESSION_NOT_RUNNING: XrResult = -16;
pub const XR_ERROR_SESSION_LOST: XrResult = -17;
pub const XR_ERROR_FORM_FACTOR_UNAVAILABLE: XrResult = -35;
pub const XR_ERROR_CALL_ORDER_INVALID: XrResult = -37;

pub const fn xr_succeeded(res: XrResult) -> bool {
    res >= 0
}

// Structure types (XrStructureType).
pub const XR_TYPE_EXTENSION_PROPERTIES: XrStructureType = 2;
pub const XR_TYPE_INSTANCE_CREATE_INFO: XrStructureType = 3;
pub const XR_TYPE_SYSTEM_GET_INFO: XrStructureType = 4;
pub const XR_TYPE_SESSION_CREATE_INFO: XrStructureType = 8;
pub const XR_TYPE_SWAPCHAIN_CREATE_INFO: XrStructureType = 9;
pub const XR_TYPE_SESSION_BEGIN_INFO: XrStructureType = 10;
pub const XR_TYPE_FRAME_END_INFO: XrStructureType = 12;
pub const XR_TYPE_EVENT_DATA_BUFFER: XrStructureType = 16;
pub const XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING: XrStructureType = 17;
pub const XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED: XrStructureType = 18;
pub const XR_TYPE_INSTANCE_PROPERTIES: XrStructureType = 32;
pub const XR_TYPE_FRAME_WAIT_INFO: XrStructureType = 33;
pub const XR_TYPE_COMPOSITION_LAYER_QUAD: XrStructureType = 36;
pub const XR_TYPE_REFERENCE_SPACE_CREATE_INFO: XrStructureType = 37;
pub const XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING: XrStructureType = 40;
pub const XR_TYPE_FRAME_STATE: XrStructureType = 44;
pub const XR_TYPE_FRAME_BEGIN_INFO: XrStructureType = 46;
pub const XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO: XrStructureType = 55;
pub const XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO: XrStructureType = 56;
pub const XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO: XrStructureType = 57;
pub const XR_TYPE_INSTANCE_CREATE_INFO_ANDROID_KHR: XrStructureType = 1_000_008_000;
pub const XR_TYPE_COMPOSITION_LAYER_CYLINDER_KHR: XrStructureType = 1_000_017_000;
pub const XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR: XrStructureType = 1_000_024_001;
pub const XR_TYPE_SWAPCHAIN_IMAGE_OPENGL_ES_KHR: XrStructureType = 1_000_024_002;
pub const XR_TYPE_GRAPHICS_REQUIREMENTS_OPENGL_ES_KHR: XrStructureType = 1_000_024_003;
pub const XR_TYPE_GRAPHICS_BINDING_EGL_MNDX: XrStructureType = 1_000_048_004;
pub const XR_TYPE_ANDROID_SURFACE_SWAPCHAIN_CREATE_INFO_FB: XrStructureType = 1_000_070_000;
pub const XR_TYPE_LOADER_INIT_INFO_ANDROID_KHR: XrStructureType = 1_000_089_000;
pub const XR_TYPE_PASSTHROUGH_CREATE_INFO_FB: XrStructureType = 1_000_118_001;
pub const XR_TYPE_PASSTHROUGH_LAYER_CREATE_INFO_FB: XrStructureType = 1_000_118_002;
pub const XR_TYPE_COMPOSITION_LAYER_PASSTHROUGH_FB: XrStructureType = 1_000_118_003;

// Form factors, views, spaces, blend modes, visibility, session states.
pub const XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY: i32 = 1;
pub const XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO: i32 = 2;

pub const XR_REFERENCE_SPACE_TYPE_VIEW: i32 = 1;
pub const XR_REFERENCE_SPACE_TYPE_LOCAL: i32 = 2;
pub const XR_REFERENCE_SPACE_TYPE_STAGE: i32 = 3;

pub const XR_ENVIRONMENT_BLEND_MODE_OPAQUE: i32 = 1;
pub const XR_ENVIRONMENT_BLEND_MODE_ADDITIVE: i32 = 2;
pub const XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND: i32 = 3;

pub const XR_EYE_VISIBILITY_BOTH: i32 = 0;

pub const XR_SESSION_STATE_UNKNOWN: i32 = 0;
pub const XR_SESSION_STATE_IDLE: i32 = 1;
pub const XR_SESSION_STATE_READY: i32 = 2;
pub const XR_SESSION_STATE_SYNCHRONIZED: i32 = 3;
pub const XR_SESSION_STATE_VISIBLE: i32 = 4;
pub const XR_SESSION_STATE_FOCUSED: i32 = 5;
pub const XR_SESSION_STATE_STOPPING: i32 = 6;
pub const XR_SESSION_STATE_LOSS_PENDING: i32 = 7;
pub const XR_SESSION_STATE_EXITING: i32 = 8;

pub const XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT: XrSwapchainUsageFlags = 0x0000_0001;
pub const XR_SWAPCHAIN_USAGE_SAMPLED_BIT: XrSwapchainUsageFlags = 0x0000_0020;

pub type XrAndroidSurfaceSwapchainFlagsFB = XrFlags64;
pub const XR_ANDROID_SURFACE_SWAPCHAIN_SYNCHRONOUS_BIT_FB: XrAndroidSurfaceSwapchainFlagsFB =
    0x0000_0001;
pub const XR_ANDROID_SURFACE_SWAPCHAIN_USE_TIMESTAMPS_BIT_FB: XrAndroidSurfaceSwapchainFlagsFB =
    0x0000_0002;

pub const XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT: XrCompositionLayerFlags =
    0x0000_0002;
pub const XR_COMPOSITION_LAYER_UNPREMULTIPLIED_ALPHA_BIT: XrCompositionLayerFlags = 0x0000_0004;

// Extension names (null-terminated ASCII strings).
pub const XR_KHR_ANDROID_CREATE_INSTANCE_EXT: &str = "XR_KHR_android_create_instance";
pub const XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT: &str = "XR_KHR_android_surface_swapchain";
pub const XR_KHR_OPENGL_ES_ENABLE_EXT: &str = "XR_KHR_opengl_es_enable";
pub const XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT: &str = "XR_KHR_composition_layer_cylinder";
pub const XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT: &str =
    "XR_FB_android_surface_swapchain_create";
pub const XR_FB_PASSTHROUGH_EXT: &str = "XR_FB_passthrough";
pub const XR_FB_DISPLAY_REFRESH_RATE_EXT: &str = "XR_FB_display_refresh_rate";
pub const XR_EXT_HAND_TRACKING_EXT: &str = "XR_EXT_hand_tracking";
pub const XR_FB_HAND_TRACKING_AIM_EXT: &str = "XR_FB_hand_tracking_aim";
pub const XR_MND_HEADLESS_EXT: &str = "XR_MND_headless";
pub const XR_MNDX_EGL_ENABLE_EXT: &str = "XR_MNDX_egl_enable";

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrQuaternionf {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl XrQuaternionf {
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrVector3f {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl XrVector3f {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrPosef {
    pub orientation: XrQuaternionf,
    pub position: XrVector3f,
}

impl XrPosef {
    pub const IDENTITY: Self = Self {
        orientation: XrQuaternionf::IDENTITY,
        position: XrVector3f::ZERO,
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrOffset2Di {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrExtent2Di {
    pub width: i32,
    pub height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrRect2Di {
    pub offset: XrOffset2Di,
    pub extent: XrExtent2Di,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrExtent2Df {
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrApplicationInfo {
    pub application_name: [c_char; XR_MAX_APPLICATION_NAME_SIZE],
    pub application_version: u32,
    pub engine_name: [c_char; XR_MAX_ENGINE_NAME_SIZE],
    pub engine_version: u32,
    pub api_version: XrVersion,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrInstanceCreateInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub create_flags: XrInstanceCreateFlags,
    pub application_info: XrApplicationInfo,
    pub enabled_api_layer_count: u32,
    pub enabled_api_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub enabled_extension_names: *const *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrExtensionProperties {
    pub ty: XrStructureType,
    pub next: *mut c_void,
    pub extension_name: [c_char; XR_MAX_EXTENSION_NAME_SIZE],
    pub extension_version: u32,
}

impl XrExtensionProperties {
    pub fn empty() -> Self {
        Self {
            ty: XR_TYPE_EXTENSION_PROPERTIES,
            next: std::ptr::null_mut(),
            extension_name: [0; XR_MAX_EXTENSION_NAME_SIZE],
            extension_version: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrLoaderInitInfoBaseHeaderKHR {
    pub ty: XrStructureType,
    pub next: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrLoaderInitInfoAndroidKHR {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub application_vm: *mut c_void,
    pub application_context: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrInstanceCreateInfoAndroidKHR {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub application_vm: *mut c_void,
    pub application_activity: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrInstanceProperties {
    pub ty: XrStructureType,
    pub next: *mut c_void,
    pub runtime_version: XrVersion,
    pub runtime_name: [c_char; XR_MAX_RUNTIME_NAME_SIZE],
}

impl XrInstanceProperties {
    pub fn empty() -> Self {
        Self {
            ty: XR_TYPE_INSTANCE_PROPERTIES,
            next: std::ptr::null_mut(),
            runtime_version: 0,
            runtime_name: [0; XR_MAX_RUNTIME_NAME_SIZE],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrGraphicsRequirementsOpenGLESKHR {
    pub ty: XrStructureType,
    pub next: *mut c_void,
    pub min_api_version_supported: XrVersion,
    pub max_api_version_supported: XrVersion,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrGraphicsBindingOpenGLESAndroidKHR {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub display: *mut c_void,
    pub config: *mut c_void,
    pub context: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrGraphicsBindingEGLMNDX {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub get_proc_address: *const c_void,
    pub display: *mut c_void,
    pub config: *mut c_void,
    pub context: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSwapchainImageBaseHeader {
    pub ty: XrStructureType,
    pub next: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSwapchainImageOpenGLESKHR {
    pub ty: XrStructureType,
    pub next: *mut c_void,
    pub image: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSwapchainImageAcquireInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSwapchainImageWaitInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub timeout: XrDuration,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSwapchainImageReleaseInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrPassthroughCreateInfoFB {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub flags: XrPassthroughFlagsFB,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrPassthroughLayerCreateInfoFB {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub passthrough: XrPassthroughFB,
    pub flags: XrPassthroughFlagsFB,
    pub purpose: XrPassthroughLayerPurposeFB,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrCompositionLayerPassthroughFB {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub flags: XrCompositionLayerFlags,
    pub space: XrSpace,
    pub layer_handle: XrPassthroughLayerFB,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSystemGetInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub form_factor: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSessionCreateInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub create_flags: XrSessionCreateFlags,
    pub system_id: XrSystemId,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrSessionBeginInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub primary_view_configuration_type: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrReferenceSpaceCreateInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub reference_space_type: i32,
    pub pose_in_reference_space: XrPosef,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrAndroidSurfaceSwapchainCreateInfoFB {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub create_flags: XrAndroidSurfaceSwapchainFlagsFB,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrSwapchainCreateInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub create_flags: XrSwapchainCreateFlags,
    pub usage_flags: XrSwapchainUsageFlags,
    pub format: i64,
    pub sample_count: u32,
    pub width: u32,
    pub height: u32,
    pub face_count: u32,
    pub array_size: u32,
    pub mip_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrSwapchainSubImage {
    pub swapchain: XrSwapchain,
    pub image_rect: XrRect2Di,
    pub image_array_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrCompositionLayerBaseHeader {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub layer_flags: XrCompositionLayerFlags,
    pub space: XrSpace,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrCompositionLayerQuad {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub layer_flags: XrCompositionLayerFlags,
    pub space: XrSpace,
    pub eye_visibility: i32,
    pub sub_image: XrSwapchainSubImage,
    pub pose: XrPosef,
    pub size: XrExtent2Df,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrCompositionLayerCylinderKHR {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub layer_flags: XrCompositionLayerFlags,
    pub space: XrSpace,
    pub eye_visibility: i32,
    pub sub_image: XrSwapchainSubImage,
    pub pose: XrPosef,
    pub radius: f32,
    pub central_angle: f32,
    pub aspect_ratio: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrFrameWaitInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XrFrameState {
    pub ty: XrStructureType,
    pub next: *mut c_void,
    pub predicted_display_time: XrTime,
    pub predicted_display_period: XrDuration,
    pub should_render: XrBool32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrFrameBeginInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrFrameEndInfo {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub display_time: XrTime,
    pub environment_blend_mode: i32,
    pub layer_count: u32,
    pub layers: *const *const XrCompositionLayerBaseHeader,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XrEventDataBuffer {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub varying: [u8; 4000],
}

impl XrEventDataBuffer {
    pub fn empty() -> Self {
        Self {
            ty: XR_TYPE_EVENT_DATA_BUFFER,
            next: std::ptr::null(),
            varying: [0; 4000],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrEventDataSessionStateChanged {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub session: XrSession,
    pub state: i32,
    pub time: XrTime,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XrEventDataReferenceSpaceChangePending {
    pub ty: XrStructureType,
    pub next: *const c_void,
    pub session: XrSession,
    pub reference_space_type: i32,
    pub change_time: XrTime,
    pub pose_valid: XrBool32,
    pub pose_in_previous_space: XrPosef,
}

// OpenXR C function pointer types.
pub type PfnXrVoidFunction = unsafe extern "C" fn();

pub type PfnXrGetInstanceProcAddr = unsafe extern "C" fn(
    instance: XrInstance,
    name: *const c_char,
    function: *mut Option<PfnXrVoidFunction>,
) -> XrResult;

pub type PfnXrInitializeLoaderKHR =
    unsafe extern "C" fn(loader_init_info: *const XrLoaderInitInfoBaseHeaderKHR) -> XrResult;

pub type PfnXrEnumerateInstanceExtensionProperties = unsafe extern "C" fn(
    layer_name: *const c_char,
    property_capacity_input: u32,
    property_count_output: *mut u32,
    properties: *mut XrExtensionProperties,
) -> XrResult;

pub type PfnXrCreateInstance = unsafe extern "C" fn(
    create_info: *const XrInstanceCreateInfo,
    instance: *mut XrInstance,
) -> XrResult;

pub type PfnXrDestroyInstance = unsafe extern "C" fn(instance: XrInstance) -> XrResult;

pub type PfnXrGetInstanceProperties = unsafe extern "C" fn(
    instance: XrInstance,
    instance_properties: *mut XrInstanceProperties,
) -> XrResult;

pub type PfnXrGetOpenGLESGraphicsRequirementsKHR = unsafe extern "C" fn(
    instance: XrInstance,
    system_id: XrSystemId,
    graphics_requirements: *mut XrGraphicsRequirementsOpenGLESKHR,
) -> XrResult;

pub type PfnXrEnumerateEnvironmentBlendModes = unsafe extern "C" fn(
    instance: XrInstance,
    system_id: XrSystemId,
    view_configuration_type: i32,
    environment_blend_mode_capacity_input: u32,
    environment_blend_mode_count_output: *mut u32,
    environment_blend_modes: *mut i32,
) -> XrResult;

pub type PfnXrEnumerateSwapchainFormats = unsafe extern "C" fn(
    session: XrSession,
    format_capacity_input: u32,
    format_count_output: *mut u32,
    formats: *mut i64,
) -> XrResult;

pub type PfnXrCreateSwapchain = unsafe extern "C" fn(
    session: XrSession,
    create_info: *const XrSwapchainCreateInfo,
    swapchain: *mut XrSwapchain,
) -> XrResult;

pub type PfnXrEnumerateSwapchainImages = unsafe extern "C" fn(
    swapchain: XrSwapchain,
    image_capacity_input: u32,
    image_count_output: *mut u32,
    images: *mut XrSwapchainImageBaseHeader,
) -> XrResult;

pub type PfnXrAcquireSwapchainImage = unsafe extern "C" fn(
    swapchain: XrSwapchain,
    acquire_info: *const XrSwapchainImageAcquireInfo,
    index: *mut u32,
) -> XrResult;

pub type PfnXrWaitSwapchainImage = unsafe extern "C" fn(
    swapchain: XrSwapchain,
    wait_info: *const XrSwapchainImageWaitInfo,
) -> XrResult;

pub type PfnXrReleaseSwapchainImage = unsafe extern "C" fn(
    swapchain: XrSwapchain,
    release_info: *const XrSwapchainImageReleaseInfo,
) -> XrResult;

pub type PfnXrEnumerateDisplayRefreshRatesFB = unsafe extern "C" fn(
    session: XrSession,
    display_refresh_rate_capacity_input: u32,
    display_refresh_rate_count_output: *mut u32,
    display_refresh_rates: *mut f32,
) -> XrResult;

pub type PfnXrGetDisplayRefreshRateFB =
    unsafe extern "C" fn(session: XrSession, display_refresh_rate: *mut f32) -> XrResult;

pub type PfnXrRequestDisplayRefreshRateFB =
    unsafe extern "C" fn(session: XrSession, display_refresh_rate: f32) -> XrResult;

pub type PfnXrCreatePassthroughFB = unsafe extern "C" fn(
    session: XrSession,
    create_info: *const XrPassthroughCreateInfoFB,
    out_passthrough: *mut XrPassthroughFB,
) -> XrResult;

pub type PfnXrDestroyPassthroughFB = unsafe extern "C" fn(passthrough: XrPassthroughFB) -> XrResult;

pub type PfnXrPassthroughStartFB = unsafe extern "C" fn(passthrough: XrPassthroughFB) -> XrResult;

pub type PfnXrPassthroughPauseFB = unsafe extern "C" fn(passthrough: XrPassthroughFB) -> XrResult;

pub type PfnXrCreatePassthroughLayerFB = unsafe extern "C" fn(
    session: XrSession,
    create_info: *const XrPassthroughLayerCreateInfoFB,
    out_layer: *mut XrPassthroughLayerFB,
) -> XrResult;

pub type PfnXrDestroyPassthroughLayerFB =
    unsafe extern "C" fn(layer: XrPassthroughLayerFB) -> XrResult;

pub type PfnXrGetSystem = unsafe extern "C" fn(
    instance: XrInstance,
    get_info: *const XrSystemGetInfo,
    system_id: *mut XrSystemId,
) -> XrResult;

pub type PfnXrCreateSession = unsafe extern "C" fn(
    instance: XrInstance,
    create_info: *const XrSessionCreateInfo,
    session: *mut XrSession,
) -> XrResult;

pub type PfnXrDestroySession = unsafe extern "C" fn(session: XrSession) -> XrResult;

pub type PfnXrBeginSession =
    unsafe extern "C" fn(session: XrSession, begin_info: *const XrSessionBeginInfo) -> XrResult;

pub type PfnXrEndSession = unsafe extern "C" fn(session: XrSession) -> XrResult;

pub type PfnXrCreateReferenceSpace = unsafe extern "C" fn(
    session: XrSession,
    create_info: *const XrReferenceSpaceCreateInfo,
    space: *mut XrSpace,
) -> XrResult;

pub type PfnXrDestroySpace = unsafe extern "C" fn(space: XrSpace) -> XrResult;

pub type PfnXrCreateSwapchainAndroidSurfaceKHR = unsafe extern "C" fn(
    session: XrSession,
    info: *const XrSwapchainCreateInfo,
    swapchain: *mut XrSwapchain,
    surface: *mut *mut c_void,
) -> XrResult;

pub type PfnXrDestroySwapchain = unsafe extern "C" fn(swapchain: XrSwapchain) -> XrResult;

pub type PfnXrPollEvent =
    unsafe extern "C" fn(instance: XrInstance, event_data: *mut XrEventDataBuffer) -> XrResult;

pub type PfnXrWaitFrame = unsafe extern "C" fn(
    session: XrSession,
    frame_wait_info: *const XrFrameWaitInfo,
    frame_state: *mut XrFrameState,
) -> XrResult;

pub type PfnXrBeginFrame =
    unsafe extern "C" fn(session: XrSession, frame_begin_info: *const XrFrameBeginInfo) -> XrResult;

pub type PfnXrEndFrame =
    unsafe extern "C" fn(session: XrSession, frame_end_info: *const XrFrameEndInfo) -> XrResult;

/// Copies a UTF-8 string into a fixed-size C buffer, always NUL-terminating it.
pub fn copy_cstr_buf<const N: usize>(src: &str) -> [c_char; N] {
    let mut out = [0 as c_char; N];
    let bytes = src.as_bytes();
    let max_len = N.saturating_sub(1);
    let len = bytes.len().min(max_len);
    for i in 0..len {
        let b = bytes[i];
        out[i] = if b == 0 { b'?' as c_char } else { b as c_char };
    }
    out
}

/// Reads a NUL-terminated ASCII/UTF-8 string from a fixed-size C buffer.
pub fn read_cstr_buf(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn layer_headers_match_base_header_prefix() {
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, ty),
            offset_of!(XrCompositionLayerQuad, ty)
        );
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, next),
            offset_of!(XrCompositionLayerQuad, next)
        );
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, layer_flags),
            offset_of!(XrCompositionLayerQuad, layer_flags)
        );
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, space),
            offset_of!(XrCompositionLayerQuad, space)
        );

        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, ty),
            offset_of!(XrCompositionLayerCylinderKHR, ty)
        );
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, next),
            offset_of!(XrCompositionLayerCylinderKHR, next)
        );
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, layer_flags),
            offset_of!(XrCompositionLayerCylinderKHR, layer_flags)
        );
        assert_eq!(
            offset_of!(XrCompositionLayerBaseHeader, space),
            offset_of!(XrCompositionLayerCylinderKHR, space)
        );
    }

    #[test]
    fn event_buffer_holds_session_state_changed() {
        assert!(size_of::<XrEventDataBuffer>() >= size_of::<XrEventDataSessionStateChanged>());
        assert!(align_of::<XrEventDataBuffer>() >= align_of::<XrEventDataSessionStateChanged>());
        assert_eq!(
            offset_of!(XrEventDataBuffer, ty),
            offset_of!(XrEventDataSessionStateChanged, ty)
        );
        assert!(
            size_of::<XrEventDataBuffer>() >= size_of::<XrEventDataReferenceSpaceChangePending>()
        );
        assert_eq!(
            offset_of!(XrEventDataBuffer, ty),
            offset_of!(XrEventDataReferenceSpaceChangePending, ty)
        );
    }

    #[test]
    fn version_packing_matches_khronos_macro() {
        assert_eq!(xr_make_version(1, 0, 34), (1u64 << 48) | 34u64);
        assert_eq!(
            xr_make_version(1, 1, 60),
            (1u64 << 48) | (1u64 << 32) | 60u64
        );
    }

    #[test]
    fn cstr_buf_round_trip_and_truncation() {
        let buf: [c_char; 8] = copy_cstr_buf("NightjarXR");
        assert_eq!(buf[7], 0);
        assert_eq!(read_cstr_buf(&buf), "Nightja");
    }
}
