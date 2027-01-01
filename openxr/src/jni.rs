//! Minimal C-ABI JNI bridge (`libnightjar_openxr.so`) connecting
//! `com.limelight.xr.OpenXrScreenBridge` to [`OpenXrScreenSession`].
//!
//! Uses raw JNI C ABI pointers so this crate keeps zero external crate dependencies.

use crate::runtime::DynamicOpenXrRuntime;
use crate::screen::{BlendMode, LockMode, ScreenConfig};
use crate::session::{AndroidInit, FrameOutcome, OpenXrScreenSession, SessionConfig};
use std::ffi::{c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub type JniEnvPtr = *mut *const JniNativeInterface;
pub type JavaVmPtr = *mut c_void;
pub type JObject = *mut c_void;
pub type JLong = i64;
pub type JInt = i32;
pub type JFloat = f32;
pub type JBoolean = u8;

/// Prefix of the JNI `JNINativeInterface_` function table up to `GetJavaVM` (index 219).
/// We only call `GetJavaVM` from `JNIEnv` to pass `JavaVM*` to `xrInitializeLoaderKHR`.
#[repr(C)]
pub struct JniNativeInterface {
    _reserved: [*const c_void; 219],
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

/// Opens an OpenXR session backed by `libopenxr_loader.so` and returns an opaque handle (`0` on failure).
///
/// # Safety
/// Must be called by the Android JVM with a valid `JNIEnv*` and non-null `Activity` `jobject`;
/// `graphics_binding_next` must be `0` or a valid pointer to an OpenXR graphics binding struct
/// that outlives this call.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeCreate(
    env: JniEnvPtr,
    _class: JObject,
    activity: JObject,
    graphics_binding_next: JLong,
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
            graphics_binding_next: graphics_binding_next as usize as *const c_void,
        };
        match OpenXrScreenSession::open(runtime, config) {
            Ok(session) => Box::into_raw(Box::new(session)) as usize as JLong,
            Err(_) => 0,
        }
    }));
    result.unwrap_or(0)
}

/// Returns the `android.view.Surface` (`jobject`) produced by `xrCreateSwapchainAndroidSurfaceKHR`.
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
        // SAFETY: `handle` is an active pointer created by `nativeCreate` and exclusively accessed by the render thread.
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

/// Recreates the Android `Surface` swapchain for a new stream resolution and returns the new `Surface`.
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
                    1920,
                    1080,
                    2.6,
                    2.5,
                    0.3,
                ),
                0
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
                Java_com_limelight_xr_OpenXrScreenBridge_nativeTickFrame(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                ),
                0
            );
            Java_com_limelight_xr_OpenXrScreenBridge_nativeSetLayout(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                2.0,
                2.0,
                0.0,
                0.0,
                0,
                0,
            );
            Java_com_limelight_xr_OpenXrScreenBridge_nativeDestroy(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            );
        }
    }
}
