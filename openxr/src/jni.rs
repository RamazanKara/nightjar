//! Minimal C-ABI JNI bridge (`libnightjar_openxr.so`) connecting
//! `com.limelight.xr.OpenXrScreenBridge` to [`OpenXrScreenSession`] and [`crate::probe::run_probe`].
//!
//! Uses raw JNI C ABI pointers so this crate keeps zero external crate dependencies.

use crate::abi::{
    XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR, XrGraphicsBindingOpenGLESAndroidKHR,
};
use crate::probe::run_probe;
use crate::runtime::DynamicOpenXrRuntime;
use crate::screen::{BlendMode, LockMode, ScreenConfig};
use crate::session::{
    AndroidInit, FrameOutcome, OpenXrScreenSession, SessionConfig, VideoSurfacePath,
};
use std::ffi::{CString, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub type JniEnvPtr = *mut *const JniNativeInterface;
pub type JavaVmPtr = *mut c_void;
pub type JObject = *mut c_void;
pub type JString = *mut c_void;
pub type JLong = i64;
pub type JInt = i32;
pub type JFloat = f32;
pub type JBoolean = u8;

/// Prefix of the JNI `JNINativeInterface_` function table up to `GetJavaVM` (index 219),
/// including `NewStringUTF` (index 167). Verified against OpenJDK `jni.h`.
#[repr(C)]
pub struct JniNativeInterface {
    _reserved_0: [*const c_void; 167],
    pub new_string_utf: unsafe extern "C" fn(env: JniEnvPtr, bytes: *const c_char) -> JString,
    _reserved_1: [*const c_void; 51],
    pub get_java_vm: unsafe extern "C" fn(env: JniEnvPtr, vm: *mut JavaVmPtr) -> c_int,
}

type LiveSession = OpenXrScreenSession<DynamicOpenXrRuntime>;

unsafe fn extract_java_vm(env: JniEnvPtr) -> Option<JavaVmPtr> {
    if env.is_null() {
        return None;
    }
    // SAFETY: caller provides a valid JNIEnv* from the JVM.
    let vtable = unsafe { *env };
    if vtable.is_null() {
        return None;
    }
    let mut vm: JavaVmPtr = std::ptr::null_mut();
    // SAFETY: vtable points to the JVM's JNINativeInterface_.
    let rc = unsafe { ((*vtable).get_java_vm)(env, &mut vm) };
    if rc == 0 && !vm.is_null() {
        Some(vm)
    } else {
        None
    }
}

unsafe fn make_java_string(env: JniEnvPtr, text: &str) -> JString {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: caller provides a valid JNIEnv*.
    let vtable = unsafe { *env };
    if vtable.is_null() {
        return std::ptr::null_mut();
    }
    let sanitized = text.replace('\0', " ");
    let Ok(cstr) = CString::new(sanitized) else {
        return std::ptr::null_mut();
    };
    // SAFETY: cstr is NUL-terminated UTF-8 and vtable is valid.
    unsafe { ((*vtable).new_string_utf)(env, cstr.as_ptr()) }
}

fn build_egl_binding(
    egl_display: JLong,
    egl_config: JLong,
    egl_context: JLong,
) -> Option<XrGraphicsBindingOpenGLESAndroidKHR> {
    if egl_display == 0 || egl_config == 0 || egl_context == 0 {
        return None;
    }
    Some(XrGraphicsBindingOpenGLESAndroidKHR {
        ty: XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR,
        next: std::ptr::null(),
        display: egl_display as usize as *mut c_void,
        config: egl_config as usize as *mut c_void,
        context: egl_context as usize as *mut c_void,
    })
}

/// Opens an OpenXR session backed by `libopenxr_loader.so` using native EGL3 handles and returns
/// an opaque handle (`0` on failure).
///
/// # Safety
/// Must be called by the Android JVM with a valid `JNIEnv*` and non-null `Activity` `jobject`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeCreate(
    env: JniEnvPtr,
    _class: JObject,
    activity: JObject,
    egl_display: JLong,
    egl_config: JLong,
    egl_context: JLong,
    video_width: JInt,
    video_height: JInt,
    width_meters: JFloat,
    distance_meters: JFloat,
    curve: JFloat,
) -> JLong {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if activity.is_null() {
            return 0;
        }
        // SAFETY: `env` comes from the JVM calling this JNI method.
        let Some(vm) = (unsafe { extract_java_vm(env) }) else {
            return 0;
        };
        let Ok(runtime) = DynamicOpenXrRuntime::open(DynamicOpenXrRuntime::DEFAULT_LIBRARY_NAME)
        else {
            return 0;
        };
        let binding = build_egl_binding(egl_display, egl_config, egl_context);
        let graphics_binding_next = binding
            .as_ref()
            .map_or(std::ptr::null(), |b| std::ptr::from_ref(b).cast());
        let config = SessionConfig {
            app_name: "Nightjar",
            screen: ScreenConfig {
                width_meters,
                distance_meters,
                curve,
                video_width: video_width.max(1) as u32,
                video_height: video_height.max(1) as u32,
                ..ScreenConfig::default()
            },
            android: Some(AndroidInit {
                application_vm: vm,
                application_context: activity,
            }),
            graphics_binding_next,
        };
        match OpenXrScreenSession::open(runtime, config) {
            Ok(session) => Box::into_raw(Box::new(session)) as usize as JLong,
            Err(_) => 0,
        }
    }));
    result.unwrap_or(0)
}

/// Runs the two-minute zero-PII headset probe and returns the formatted report string.
///
/// # Safety
/// Must be called by the Android JVM with a valid `JNIEnv*` and non-null `Activity` `jobject`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeRunProbe(
    env: JniEnvPtr,
    _class: JObject,
    activity: JObject,
    egl_display: JLong,
    egl_config: JLong,
    egl_context: JLong,
    android_api_level: JInt,
) -> JString {
    if env.is_null() || activity.is_null() {
        return std::ptr::null_mut();
    }
    let text = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `env` comes from the JVM calling this JNI method.
        let Some(vm) = (unsafe { extract_java_vm(env) }) else {
            return "# Nightjar OpenXR Headset Probe Report (no personal data)\nfailure_reason=GetJavaVM_failed\n".to_string();
        };
        let runtime = match DynamicOpenXrRuntime::open(DynamicOpenXrRuntime::DEFAULT_LIBRARY_NAME) {
            Ok(rt) => rt,
            Err(err) => {
                return format!(
                    "# Nightjar OpenXR Headset Probe Report (no personal data)\nandroid_api_level={}\nvideo_path=FlatWindowFallback\nfailure_reason={err}\n",
                    android_api_level.max(0)
                );
            }
        };
        let binding = build_egl_binding(egl_display, egl_config, egl_context);
        let graphics_binding_next = binding
            .as_ref()
            .map_or(std::ptr::null(), |b| std::ptr::from_ref(b).cast());
        let config = SessionConfig {
            app_name: "Nightjar Probe",
            screen: ScreenConfig::default(),
            android: Some(AndroidInit {
                application_vm: vm,
                application_context: activity,
            }),
            graphics_binding_next,
        };
        run_probe(runtime, config, android_api_level.max(0) as u32, 30).format_report_file()
    }))
    .unwrap_or_else(|_| {
        "# Nightjar OpenXR Headset Probe Report (no personal data)\nfailure_reason=native_panic\n"
            .to_string()
    });
    // SAFETY: `env` was checked non-null and comes from the JVM.
    unsafe { make_java_string(env, &text) }
}

/// Returns the `android.view.Surface` (`jobject`) produced by `xrCreateSwapchainAndroidSurfaceKHR`,
/// or null if the session is using the GLES `SurfaceTexture` fallback path.
///
/// # Safety
/// `handle` must be `0` or an active handle returned by [`Java_com_limelight_xr_OpenXrScreenBridge_nativeCreate`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeGetSurface(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JObject {
    if handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &*(handle as usize as *const LiveSession) };
        session.surface_ptr()
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Returns `1` when the session is using the GLES `SurfaceTexture` fallback path instead of
/// `XR_KHR_android_surface_swapchain`.
///
/// # Safety
/// `handle` must be `0` or an active handle returned by [`Java_com_limelight_xr_OpenXrScreenBridge_nativeCreate`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeIsGlesFallback(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &*(handle as usize as *const LiveSession) };
        u8::from(session.video_surface_path() == VideoSurfacePath::GlesSurfaceTextureFallback)
    }))
    .unwrap_or(0)
}

/// Acquires the next GLES swapchain texture ID in fallback mode (`0` in direct surface mode or on error).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeAcquireFallbackTexture(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &mut *(handle as usize as *mut LiveSession) };
        session.acquire_fallback_texture().unwrap_or(0) as JInt
    }))
    .unwrap_or(0)
}

/// Releases the currently acquired GLES fallback swapchain texture.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseFallbackTexture(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &mut *(handle as usize as *mut LiveSession) };
        let _ = session.release_fallback_texture();
    }));
}

/// Updates virtual screen placement and curvature.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeSetLayout(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    width_meters: JFloat,
    distance_meters: JFloat,
    curve: JFloat,
    vertical_offset_meters: JFloat,
    head_locked: JBoolean,
    passthrough: JBoolean,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &mut *(handle as usize as *mut LiveSession) };
        let mut next = session.screen();
        next.width_meters = width_meters;
        next.distance_meters = distance_meters;
        next.curve = curve;
        next.vertical_offset_meters = vertical_offset_meters;
        next.lock_mode = if head_locked != 0 {
            LockMode::HeadFollow
        } else {
            LockMode::RoomLocal
        };
        next.blend_mode = if passthrough != 0 {
            BlendMode::PassthroughAlpha
        } else {
            BlendMode::Opaque
        };
        session.set_screen(next);
    }));
}

/// Recreates the active video swapchain for a new stream resolution and returns the new `Surface`
/// (or null in GLES fallback mode).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeReconfigureVideoSize(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    video_width: JInt,
    video_height: JInt,
) -> JObject {
    if handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &mut *(handle as usize as *mut LiveSession) };
        session
            .reconfigure_video_size(video_width.max(1) as u32, video_height.max(1) as u32)
            .unwrap_or(std::ptr::null_mut())
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Advances one OpenXR compositor frame. Returns `1` while active, `0` when the session exited or failed.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeTickFrame(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active pointer created by `nativeCreate`.
        let session = unsafe { &mut *(handle as usize as *mut LiveSession) };
        match session.tick_frame() {
            Ok(FrameOutcome::Exited) | Err(_) => 0,
            Ok(_) => 1,
        }
    }))
    .unwrap_or(0)
}

/// Tears down the OpenXR session, swapchain, and instance.
///
/// # Safety
/// `handle` must be `0` or an active handle not previously destroyed and not used after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeDestroy(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` was created by `Box::into_raw` in `nativeCreate` and is destroyed once.
        drop(unsafe { Box::from_raw(handle as usize as *mut LiveSession) });
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn jni_vtable_offsets_match_openjdk_spec() {
        let ptr_size = std::mem::size_of::<*const c_void>();
        assert_eq!(
            offset_of!(JniNativeInterface, new_string_utf),
            167 * ptr_size
        );
        assert_eq!(offset_of!(JniNativeInterface, get_java_vm), 219 * ptr_size);
    }

    #[test]
    fn null_handles_are_safe_no_ops() {
        // SAFETY: passing null/0 handles explicitly exercises the defensive guards.
        unsafe {
            assert_eq!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeCreate(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    1920,
                    1080,
                    2.6,
                    2.5,
                    0.3,
                ),
                0
            );
            assert!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeRunProbe(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    34,
                )
                .is_null()
            );
            assert!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeGetSurface(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                )
                .is_null()
            );
            assert_eq!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeIsGlesFallback(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                ),
                0
            );
            assert_eq!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeAcquireFallbackTexture(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                ),
                0
            );
            Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseFallbackTexture(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            );
            assert_eq!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeTickFrame(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                ),
                0
            );
            Java_com_limelight_xr_OpenXrScreenBridge_nativeDestroy(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            );
        }
    }
}
