//! Minimal C-ABI JNI bridge (`libnightjar_openxr.so`) connecting
//! `com.limelight.xr.OpenXrScreenBridge` to [`OpenXrScreenSession`] and
//! [`crate::probe::run_probe_with_wait`].
//!
//! Uses raw JNI C ABI pointers so this crate keeps zero external crate dependencies, and promotes
//! every `Context`, `Activity`, and OpenXR `Surface` object to JNI global references so ART
//! CheckJNI never sees a deleted local reference across calls (C1).

use crate::abi::{
    XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR, XrGraphicsBindingOpenGLESAndroidKHR,
};
use crate::bar::BarAction;
use crate::input::{InputSource, InputTarget};
use crate::probe::run_probe_with_wait;
use crate::runtime::DynamicOpenXrRuntime;
use crate::screen::{LockMode, ScreenConfig};
use crate::session::{
    AndroidInit, FrameOutcome, OpenXrScreenSession, SessionConfig, SessionLifecycle,
    SurfaceRefHooks, TickAction, VideoSurfacePath,
};
use std::ffi::{CString, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::time::Duration;

pub type JniEnvPtr = *mut *const JniNativeInterface;
pub type JavaVmPtr = *mut *const JniInvokeInterface;
pub type JObject = *mut c_void;
pub type JString = *mut c_void;
pub type JIntArray = *mut c_void;
pub type JLong = i64;
pub type JInt = i32;
pub type JFloat = f32;
pub type JBoolean = u8;

const JNI_OK: c_int = 0;
const JNI_EDETACHED: c_int = -2;
const JNI_VERSION_1_6: c_int = 0x0001_0006;

/// Prefix of the JNI `JNINativeInterface_` function table verified against NDK 29 `jni.h`.
#[repr(C)]
pub struct JniNativeInterface {
    _reserved_0: [*const c_void; 21],
    pub new_global_ref: unsafe extern "C" fn(env: JniEnvPtr, obj: JObject) -> JObject,
    pub delete_global_ref: unsafe extern "C" fn(env: JniEnvPtr, global_ref: JObject),
    pub delete_local_ref: unsafe extern "C" fn(env: JniEnvPtr, local_ref: JObject),
    _reserved_1: [*const c_void; 1],
    pub new_local_ref: unsafe extern "C" fn(env: JniEnvPtr, obj: JObject) -> JObject,
    _reserved_2: [*const c_void; 141],
    pub new_string_utf: unsafe extern "C" fn(env: JniEnvPtr, bytes: *const c_char) -> JString,
    _reserved_3: [*const c_void; 43],
    pub set_int_array_region: unsafe extern "C" fn(
        env: JniEnvPtr,
        array: JIntArray,
        start: JInt,
        len: JInt,
        buf: *const JInt,
    ),
    _reserved_4: [*const c_void; 7],
    pub get_java_vm: unsafe extern "C" fn(env: JniEnvPtr, vm: *mut JavaVmPtr) -> c_int,
}

/// JNI `JNIInvokeInterface_` function table verified against NDK 29 `jni.h`.
#[repr(C)]
pub struct JniInvokeInterface {
    _reserved_0: [*const c_void; 4],
    pub attach_current_thread:
        unsafe extern "C" fn(vm: JavaVmPtr, p_env: *mut JniEnvPtr, thr_args: *mut c_void) -> c_int,
    pub detach_current_thread: unsafe extern "C" fn(vm: JavaVmPtr) -> c_int,
    pub get_env:
        unsafe extern "C" fn(vm: JavaVmPtr, p_env: *mut *mut c_void, version: c_int) -> c_int,
}

type LiveSession = OpenXrScreenSession<DynamicOpenXrRuntime>;

/// Process-global JNI reference to `ApplicationContext` for `xrInitializeLoaderKHR`.
static LOADER_APP_CONTEXT: OnceLock<usize> = OnceLock::new();

/// Owns a live OpenXR session alongside the Activity global ref it depends on.
/// `session` is dropped FIRST (calling `xrDestroyInstance`) before `activity_global_ref` is freed.
struct JniSessionBox {
    session: Option<LiveSession>,
    vm: JavaVmPtr,
    activity_global_ref: JObject,
}

impl JniSessionBox {
    fn session(&self) -> Option<&LiveSession> {
        self.session.as_ref()
    }

    fn session_mut(&mut self) -> Option<&mut LiveSession> {
        self.session.as_mut()
    }
}

impl Drop for JniSessionBox {
    fn drop(&mut self) {
        // Destroy OpenXR swapchains, session, and instance while the Activity global ref is valid.
        drop(self.session.take());
        if !self.activity_global_ref.is_null() {
            // SAFETY: activity_global_ref was created via NewGlobalRef on `self.vm`.
            unsafe {
                delete_global_ref_via_vm(self.vm, self.activity_global_ref);
            }
            self.activity_global_ref = std::ptr::null_mut();
        }
    }
}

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
    if rc == JNI_OK && !vm.is_null() {
        Some(vm)
    } else {
        None
    }
}

unsafe fn with_jni_env<R, F: FnOnce(JniEnvPtr) -> R>(vm: JavaVmPtr, f: F) -> Option<R> {
    if vm.is_null() {
        return None;
    }
    // SAFETY: vm is a valid JavaVM* stored from the active Android process.
    let invoke = unsafe { *vm };
    if invoke.is_null() {
        return None;
    }
    let mut raw_env: *mut c_void = std::ptr::null_mut();
    // SAFETY: JNI GetEnv checks whether the current thread is already attached.
    let rc = unsafe { ((*invoke).get_env)(vm, &mut raw_env, JNI_VERSION_1_6) };
    if rc == JNI_OK && !raw_env.is_null() {
        return Some(f(raw_env.cast()));
    }
    if rc == JNI_EDETACHED {
        let mut attached_env: JniEnvPtr = std::ptr::null_mut();
        // SAFETY: AttachCurrentThread attaches this thread temporarily so we can call JNI safely.
        let attach_rc = unsafe {
            ((*invoke).attach_current_thread)(vm, &mut attached_env, std::ptr::null_mut())
        };
        if attach_rc == JNI_OK && !attached_env.is_null() {
            let out = f(attached_env);
            // SAFETY: We attached this thread above, so detach it before returning.
            unsafe {
                let _ = ((*invoke).detach_current_thread)(vm);
            }
            return Some(out);
        }
    }
    None
}

unsafe fn new_global_ref(env: JniEnvPtr, obj: JObject) -> JObject {
    if env.is_null() || obj.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: env is a valid JNIEnv*.
    let vtable = unsafe { *env };
    if vtable.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: obj is a valid JNI object reference.
    unsafe { ((*vtable).new_global_ref)(env, obj) }
}

unsafe fn new_local_ref(env: JniEnvPtr, obj: JObject) -> JObject {
    if env.is_null() || obj.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: env is a valid JNIEnv*.
    let vtable = unsafe { *env };
    if vtable.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: obj is a live JNI global reference.
    unsafe { ((*vtable).new_local_ref)(env, obj) }
}

unsafe fn delete_global_ref_via_vm(vm: JavaVmPtr, global_ref: JObject) {
    if vm.is_null() || global_ref.is_null() {
        return;
    }
    // SAFETY: vm is valid; deletes global_ref on the current or temporarily attached thread.
    unsafe {
        let _ = with_jni_env(vm, |env| {
            let vtable = *env;
            if !vtable.is_null() {
                ((*vtable).delete_global_ref)(env, global_ref);
            }
        });
    }
}

fn promote_surface_global(vm_raw: *mut c_void, raw_surface: *mut c_void) -> *mut c_void {
    if vm_raw.is_null() || raw_surface.is_null() {
        return std::ptr::null_mut();
    }
    let vm: JavaVmPtr = vm_raw.cast();
    // SAFETY: Called on the OpenXR render thread immediately after xrCreateSwapchainAndroidSurfaceKHR.
    unsafe {
        with_jni_env(vm, |env| {
            let vtable = *env;
            if vtable.is_null() {
                return std::ptr::null_mut();
            }
            let global = ((*vtable).new_global_ref)(env, raw_surface);
            // Delete the raw local reference returned by OpenXR so the local ref table never leaks.
            ((*vtable).delete_local_ref)(env, raw_surface);
            global
        })
        .unwrap_or(std::ptr::null_mut())
    }
}

fn release_surface_global(vm_raw: *mut c_void, global_surface: *mut c_void) {
    if vm_raw.is_null() || global_surface.is_null() {
        return;
    }
    // SAFETY: global_surface was created by promote_surface_global on this JavaVM.
    unsafe {
        delete_global_ref_via_vm(vm_raw.cast(), global_surface);
    }
}

fn surface_hooks_for_vm(vm: JavaVmPtr) -> SurfaceRefHooks {
    SurfaceRefHooks {
        vm: vm.cast(),
        promote_global: promote_surface_global,
        release_global: release_surface_global,
    }
}

/// Promotes `app_context` (or `fallback_activity`) once into a process-global ref for
/// `xrInitializeLoaderKHR`, avoiding dangling local refs or pinned destroyed Activities (C1).
unsafe fn ensure_loader_context_global(env: JniEnvPtr, app_context: JObject) -> Option<JObject> {
    if let Some(&addr) = LOADER_APP_CONTEXT.get() {
        return Some(addr as JObject);
    }
    // SAFETY: env and app_context are valid JNI references from the active call.
    let global = unsafe { new_global_ref(env, app_context) };
    if global.is_null() {
        return None;
    }
    match LOADER_APP_CONTEXT.set(global as usize) {
        Ok(()) => Some(global),
        Err(_) => {
            // Another thread won the race: delete our duplicate global ref and return the stored one.
            let vtable = unsafe { *env };
            if !vtable.is_null() {
                unsafe {
                    ((*vtable).delete_global_ref)(env, global);
                }
            }
            LOADER_APP_CONTEXT.get().map(|&addr| addr as JObject)
        }
    }
}

/// Converts a Rust string to a JNI `jstring`, sanitizing to ASCII so ART CheckJNI Modified UTF-8
/// never aborts on unexpected runtime strings (H6).
unsafe fn make_java_string(env: JniEnvPtr, text: &str) -> JString {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: caller provides a valid JNIEnv*.
    let vtable = unsafe { *env };
    if vtable.is_null() {
        return std::ptr::null_mut();
    }
    let ascii: String = text
        .chars()
        .map(|c| {
            if c == '\n' || c == '\t' || (c.is_ascii() && !c.is_ascii_control()) {
                c
            } else {
                ' '
            }
        })
        .collect();
    let Ok(cstr) = CString::new(ascii) else {
        return std::ptr::null_mut();
    };
    // SAFETY: cstr is pure ASCII NUL-terminated UTF-8 (valid Modified UTF-8) and vtable is valid.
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

/// Clears one acquired GLES swapchain texture to a clean dark-slate test color and flushes GPU
/// commands before `xrReleaseSwapchainImage` during the probe (C5).
#[cfg(unix)]
fn clear_gles_probe_texture(tex_id: u32) {
    if tex_id == 0 {
        return;
    }
    const RTLD_NOW: c_int = 2;
    const GL_FRAMEBUFFER: u32 = 0x8D40;
    const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
    const GL_TEXTURE_2D: u32 = 0x0DE1;
    const GL_COLOR_BUFFER_BIT: u32 = 0x0000_4000;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    type PfnGenFramebuffers = unsafe extern "C" fn(c_int, *mut u32);
    type PfnBindFramebuffer = unsafe extern "C" fn(u32, u32);
    type PfnFramebufferTexture2D = unsafe extern "C" fn(u32, u32, u32, u32, c_int);
    type PfnClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
    type PfnClear = unsafe extern "C" fn(u32);
    type PfnFinish = unsafe extern "C" fn();
    type PfnDeleteFramebuffers = unsafe extern "C" fn(c_int, *const u32);

    // SAFETY: Called on the active EGL3 context thread during the probe; symbols come from libGLESv2.
    unsafe {
        let lib = dlopen(c"libGLESv2.so".as_ptr(), RTLD_NOW);
        if lib.is_null() {
            return;
        }
        let s_gen = dlsym(lib, c"glGenFramebuffers".as_ptr());
        let s_bind = dlsym(lib, c"glBindFramebuffer".as_ptr());
        let s_att = dlsym(lib, c"glFramebufferTexture2D".as_ptr());
        let s_col = dlsym(lib, c"glClearColor".as_ptr());
        let s_clr = dlsym(lib, c"glClear".as_ptr());
        let s_fin = dlsym(lib, c"glFinish".as_ptr());
        let s_del = dlsym(lib, c"glDeleteFramebuffers".as_ptr());
        if !s_gen.is_null()
            && !s_bind.is_null()
            && !s_att.is_null()
            && !s_col.is_null()
            && !s_clr.is_null()
            && !s_fin.is_null()
            && !s_del.is_null()
        {
            let gl_gen: PfnGenFramebuffers = std::mem::transmute(s_gen);
            let gl_bind: PfnBindFramebuffer = std::mem::transmute(s_bind);
            let gl_att: PfnFramebufferTexture2D = std::mem::transmute(s_att);
            let gl_col: PfnClearColor = std::mem::transmute(s_col);
            let gl_clr: PfnClear = std::mem::transmute(s_clr);
            let gl_fin: PfnFinish = std::mem::transmute(s_fin);
            let gl_del: PfnDeleteFramebuffers = std::mem::transmute(s_del);

            let mut fbo = 0u32;
            gl_gen(1, &mut fbo);
            if fbo != 0 {
                gl_bind(GL_FRAMEBUFFER, fbo);
                gl_att(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    tex_id,
                    0,
                );
                gl_col(0.08, 0.11, 0.16, 1.0);
                gl_clr(GL_COLOR_BUFFER_BIT);
                gl_fin();
                gl_bind(GL_FRAMEBUFFER, 0);
                gl_del(1, &fbo);
            }
        }
        let _ = dlclose(lib);
    }
}

#[cfg(not(unix))]
fn clear_gles_probe_texture(_tex_id: u32) {}

/// Opens an OpenXR session backed by `libopenxr_loader.so` using native EGL3 handles and returns
/// an opaque handle (`0` on failure).
///
/// # Safety
/// Must be called by the Android JVM with a valid `JNIEnv*` and non-null `Context` / `Activity`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeCreate(
    env: JniEnvPtr,
    _class: JObject,
    app_context: JObject,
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
        let loader_src = if app_context.is_null() {
            activity
        } else {
            app_context
        };
        // SAFETY: Promotes ApplicationContext once to a process-global ref for xrInitializeLoaderKHR.
        let Some(loader_ctx_global) = (unsafe { ensure_loader_context_global(env, loader_src) })
        else {
            return 0;
        };
        // SAFETY: Promotes Activity to a global ref held for the lifetime of the XrInstance (C1).
        let activity_global = unsafe { new_global_ref(env, activity) };
        if activity_global.is_null() {
            return 0;
        }

        let Ok(runtime) = DynamicOpenXrRuntime::open(DynamicOpenXrRuntime::DEFAULT_LIBRARY_NAME)
        else {
            unsafe {
                delete_global_ref_via_vm(vm, activity_global);
            }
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
                application_vm: vm.cast(),
                loader_context: loader_ctx_global,
                activity: activity_global,
            }),
            surface_hooks: Some(surface_hooks_for_vm(vm)),
            graphics_binding_next,
            allow_headless: false,
        };
        match OpenXrScreenSession::open(runtime, config) {
            Ok(session) => {
                let boxed = Box::new(JniSessionBox {
                    session: Some(session),
                    vm,
                    activity_global_ref: activity_global,
                });
                Box::into_raw(boxed) as usize as JLong
            }
            Err(_) => {
                unsafe {
                    delete_global_ref_via_vm(vm, activity_global);
                }
                0
            }
        }
    }));
    result.unwrap_or(0)
}

/// Runs the two-minute zero-PII headset probe and returns the formatted report string.
///
/// # Safety
/// Must be called by the Android JVM with a valid `JNIEnv*` and non-null `Context` / `Activity`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeRunProbe(
    env: JniEnvPtr,
    _class: JObject,
    app_context: JObject,
    activity: JObject,
    egl_display: JLong,
    egl_config: JLong,
    egl_context: JLong,
    android_api_level: JInt,
) -> JString {
    if env.is_null() || activity.is_null() {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `env` comes from the JVM calling this JNI method.
        let Some(vm) = (unsafe { extract_java_vm(env) }) else {
            return unsafe {
                make_java_string(
                    env,
                    "# Nightjar Headset Probe (no personal data)\nfailure: GetJavaVM_failed\n",
                )
            };
        };
        let loader_src = if app_context.is_null() {
            activity
        } else {
            app_context
        };
        let Some(loader_ctx_global) = (unsafe { ensure_loader_context_global(env, loader_src) })
        else {
            return unsafe {
                make_java_string(
                    env,
                    "# Nightjar Headset Probe (no personal data)\nfailure: global_ctx_failed\n",
                )
            };
        };
        let activity_global = unsafe { new_global_ref(env, activity) };
        if activity_global.is_null() {
            return unsafe {
                make_java_string(
                    env,
                    "# Nightjar Headset Probe (no personal data)\nfailure: global_act_failed\n",
                )
            };
        }

        let text = match DynamicOpenXrRuntime::open(DynamicOpenXrRuntime::DEFAULT_LIBRARY_NAME) {
            Ok(runtime) => {
                let binding = build_egl_binding(egl_display, egl_config, egl_context);
                let graphics_binding_next = binding
                    .as_ref()
                    .map_or(std::ptr::null(), |b| std::ptr::from_ref(b).cast());
                let config = SessionConfig {
                    app_name: "Nightjar Probe",
                    screen: ScreenConfig::default(),
                    android: Some(AndroidInit {
                        application_vm: vm.cast(),
                        loader_context: loader_ctx_global,
                        activity: activity_global,
                    }),
                    surface_hooks: Some(surface_hooks_for_vm(vm)),
                    graphics_binding_next,
                    allow_headless: false,
                };
                run_probe_with_wait(
                    runtime,
                    config,
                    android_api_level.max(0) as u32,
                    15,
                    Duration::from_secs(5),
                    clear_gles_probe_texture,
                )
                .format_report_file()
            }
            Err(err) => format!(
                "# Nightjar Headset Probe (no personal data)\napi_level: {}\npath: flat_window\nfailure: {err}\n",
                android_api_level.max(0)
            ),
        };
        // SAFETY: Probe session has already been dropped above; safe to delete Activity global ref.
        unsafe {
            delete_global_ref_via_vm(vm, activity_global);
            make_java_string(env, &text)
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Returns a new local JNI reference to the `android.view.Surface` produced by
/// `xrCreateSwapchainAndroidSurfaceKHR`, or null in GLES fallback mode (C1).
///
/// # Safety
/// `handle` must be `0` or an active handle returned by `nativeCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeGetSurface(
    env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JObject {
    if env.is_null() || handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` is an active JniSessionBox pointer owned by the render thread.
        let holder = unsafe { &*(handle as usize as *const JniSessionBox) };
        let Some(session) = holder.session() else {
            return std::ptr::null_mut();
        };
        // SAFETY: session.surface_ptr() is a live JNI global ref; return a fresh local ref to ART.
        unsafe { new_local_ref(env, session.surface_ptr()) }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Returns `1` when the session is using the GLES `SurfaceTexture` fallback path.
///
/// # Safety
/// `handle` must be `0` or an active handle returned by `nativeCreate`.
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
        // SAFETY: `handle` is an active JniSessionBox pointer.
        let holder = unsafe { &*(handle as usize as *const JniSessionBox) };
        holder.session().map_or(0, |s| {
            u8::from(s.video_surface_path() == VideoSurfacePath::GlesSurfaceTextureFallback)
        })
    }))
    .unwrap_or(0)
}

/// Acquires the next GLES swapchain texture ID in fallback mode (`0` otherwise).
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
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder
            .session_mut()
            .and_then(|s| s.acquire_fallback_texture().ok())
            .unwrap_or(0) as JInt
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
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        if let Some(session) = holder.session_mut() {
            let _ = session.release_fallback_texture();
        }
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
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        if let Some(session) = holder.session_mut() {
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
            session.set_screen(next);
            let _ = session.set_passthrough_enabled(passthrough != 0);
        }
    }));
}

/// Requests the closest headset display refresh rate for `stream_fps` (restored on destroy).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeRequestRefreshRate(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    stream_fps: JFloat,
    passthrough: JBoolean,
) -> JFloat {
    if handle == 0 {
        return 0.0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder
            .session_mut()
            .and_then(|s| {
                s.request_stream_refresh_rate(stream_fps, passthrough != 0)
                    .ok()
                    .flatten()
            })
            .unwrap_or(0.0)
    }))
    .unwrap_or(0.0)
}

/// Returns `1` when the GLES fallback swapchain uses `GL_SRGB8_ALPHA8` so Java linearizes sRGB
/// inputs before writing into the sRGB FBO (C4).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeIsSrgbSwapchain(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &*(handle as usize as *const JniSessionBox) };
        holder
            .session()
            .map_or(0, |s| u8::from(s.is_srgb_swapchain()))
    }))
    .unwrap_or(0)
}

/// First half of a frame tick (C3): returns `0=Exit/Lost, 1=NotRunning(sleep), 2=SkipRender, 3=ShouldRender`.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeBeginTick(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return 0;
        };
        match session.begin_tick() {
            Ok(TickAction::NotRunning) => 1,
            Ok(TickAction::Render {
                should_render: false,
                ..
            }) => 2,
            Ok(TickAction::Render {
                should_render: true,
                ..
            }) => 3,
            Ok(TickAction::Exited | TickAction::SessionLost) | Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

/// Second half of a frame tick (C3): calls `xrEndFrame`. Returns `1` while active, `0` on exit/loss.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeEndTick(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    should_render: JBoolean,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return 0;
        };
        match session.end_tick(should_render != 0) {
            Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) | Err(_) => 0,
            Ok(_) => 1,
        }
    }))
    .unwrap_or(0)
}

/// Returns `1` once when `XR_SESSION_STATE_STOPPING` occurred (sticky across `STOPPING -> IDLE`, C7).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeTakeStoppingEvent(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder
            .session_mut()
            .map_or(0, |s| u8::from(s.take_stopping_event()))
    }))
    .unwrap_or(0)
}

/// Releases the idle UI swapchain on low-memory events (H7).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseUiSwapchain(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        if let Some(session) = holder.session_mut() {
            session.release_ui_swapchain();
        }
    }));
}

/// Ensures the slim 6-button bar swapchain (`768x96`) and returns a local `Surface` ref (or null in GLES).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeEnsureBarSurface(
    env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    width: JInt,
    height: JInt,
) -> JObject {
    if env.is_null() || handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return std::ptr::null_mut();
        };
        match session.ensure_bar_swapchain(width.max(1) as u32, height.max(1) as u32) {
            Ok(global_surface) => unsafe { new_local_ref(env, global_surface) },
            Err(_) => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Acquires the next GLES texture ID for the slim bar swapchain (`0` otherwise).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeAcquireBarFallbackTexture(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder
            .session_mut()
            .and_then(|s| s.acquire_bar_fallback_texture().ok())
            .unwrap_or(0) as JInt
    }))
    .unwrap_or(0)
}

/// Releases the previously acquired slim bar GLES fallback texture.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseBarFallbackTexture(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        if let Some(session) = holder.session_mut() {
            let _ = session.release_bar_fallback_texture();
        }
    }));
}

fn bar_action_code(action: Option<BarAction>) -> JInt {
    match action {
        None => -1,
        Some(BarAction::Size) => 0,
        Some(BarAction::Distance) => 1,
        Some(BarAction::Curve) => 2,
        Some(BarAction::RoomDark) => 3,
        Some(BarAction::Recenter) => 4,
        Some(BarAction::Exit) => 5,
    }
}

/// Polls real OpenXR actions, runs authoritative Rust input arbitration (including hold-back,
/// radial deadzone, D-pad/Back, and slim bar actions), and writes 20 integers into `out_buf` via
/// `SetIntArrayRegion` (zero Java re-clamping — C6, H2, M3, M4):
/// `[0]target [1]source [2]barHover [3]barClick [4]padButtons [5]lt [6]rt [7]lx [8]ly [9]rx [10]ry`
/// `[11]onScreen [12]px [13]py [14]mouseMask [15]scrollV [16]widthCm [17]distCm [18]curvePct [19]roomOn`
///
/// # Safety
/// `env` and `out_buf` (length >= 20) must be valid JNI references; `handle` owned by render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativePollInputInto(
    env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    external_gamepad_connected: JBoolean,
    now_ns: JLong,
    out_buf: JIntArray,
) -> JBoolean {
    if env.is_null() || handle == 0 || out_buf.is_null() {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return 0;
        };
        let res = session.poll_auto_input(external_gamepad_connected != 0, now_ns);
        let target_code = match res.target {
            InputTarget::Suppressed => 0,
            InputTarget::SlimBar(_) => 1,
            InputTarget::UiPointer => 2,
            InputTarget::ExternalGamepadWins => 3,
            InputTarget::StreamGamepad => 4,
            InputTarget::StreamPointer => 5,
        };
        let source_code = match res.source {
            InputSource::None => 0,
            InputSource::ControllerRay => 1,
            InputSource::ControllerGamepad => 2,
            InputSource::ExternalGamepad => 3,
        };
        let mouse_mask = i32::from(res.pointer.left_down)
            | (i32::from(res.pointer.right_down) << 1)
            | (i32::from(res.pointer.middle_down) << 2);
        let scr = session.screen();
        let vals: [JInt; 20] = [
            target_code,
            source_code,
            bar_action_code(session.bar_hovered()),
            bar_action_code(res.bar_clicked),
            res.gamepad.buttons as JInt,
            i32::from(res.gamepad.left_trigger),
            i32::from(res.gamepad.right_trigger),
            i32::from(res.gamepad.left_x),
            i32::from(res.gamepad.left_y),
            i32::from(res.gamepad.right_x),
            i32::from(res.gamepad.right_y),
            i32::from(res.pointer.on_screen),
            i32::from(res.pointer.pixel_x),
            i32::from(res.pointer.pixel_y),
            mouse_mask,
            i32::from(res.pointer.scroll_v),
            (scr.width_meters * 100.0).round() as JInt,
            (scr.distance_meters * 100.0).round() as JInt,
            (scr.curve * 100.0).round() as JInt,
            i32::from(session.is_passthrough_enabled()),
        ];
        // SAFETY: `env` and `out_buf` (Java int[20]) come from the caller.
        let vtable = unsafe { *env };
        if vtable.is_null() {
            return 0;
        }
        unsafe {
            ((*vtable).set_int_array_region)(env, out_buf, 0, vals.len() as JInt, vals.as_ptr());
        }
        1
    }))
    .unwrap_or(0)
}

/// Recreates the active video swapchain for a new stream resolution and returns a fresh local JNI
/// reference to the new `Surface` (or null in GLES fallback mode).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeReconfigureVideoSize(
    env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    video_width: JInt,
    video_height: JInt,
) -> JObject {
    if env.is_null() || handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return std::ptr::null_mut();
        };
        match session.reconfigure_video_size(video_width.max(1) as u32, video_height.max(1) as u32)
        {
            Ok(global_surface) => unsafe { new_local_ref(env, global_surface) },
            Err(_) => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Creates or reuses the dedicated UI swapchain for `VirtualDisplay` + `Presentation` and returns
/// a fresh local JNI reference to its direct Android `Surface` (or null in GLES fallback mode).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeEnsureUiSurface(
    env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    width: JInt,
    height: JInt,
) -> JObject {
    if env.is_null() || handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return std::ptr::null_mut();
        };
        match session.ensure_ui_swapchain(width.max(1) as u32, height.max(1) as u32) {
            Ok(global_surface) => unsafe { new_local_ref(env, global_surface) },
            Err(_) => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Acquires the next GLES texture ID for the UI swapchain in fallback mode (`0` otherwise).
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeAcquireUiFallbackTexture(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder
            .session_mut()
            .and_then(|s| s.acquire_ui_fallback_texture().ok())
            .unwrap_or(0) as JInt
    }))
    .unwrap_or(0)
}

/// Releases the previously acquired UI GLES fallback texture before `nativeTickFrame`.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseUiFallbackTexture(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        if let Some(session) = holder.session_mut() {
            let _ = session.release_ui_fallback_texture();
        }
    }));
}

/// Updates seamless UI/stream presentation phase without a black gap.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeTransition(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
    op: JInt,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        if let Some(session) = holder.session_mut() {
            match op {
                0 => session.begin_switch_to_ui(),
                1 => session.begin_switch_to_stream(),
                2 => session.notify_stream_frame_ready(),
                3 => session.notify_ui_frame_ready(),
                4 => session.set_ui_overlay_visible(true),
                5 => session.set_ui_overlay_visible(false),
                6 => session.recenter(),
                _ => {}
            }
        }
    }));
}

/// Returns the current lifecycle code.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeGetLifecycleCode(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JInt {
    if handle == 0 {
        return 6;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &*(handle as usize as *const JniSessionBox) };
        match holder.session().map(OpenXrScreenSession::lifecycle) {
            Some(SessionLifecycle::Idle) => 0,
            Some(SessionLifecycle::Synchronized) => 1,
            Some(SessionLifecycle::Visible) => 2,
            Some(SessionLifecycle::Focused) => 3,
            Some(SessionLifecycle::Stopping) => 4,
            Some(SessionLifecycle::LossPending) => 5,
            Some(SessionLifecycle::Exiting) | None => 6,
        }
    }))
    .unwrap_or(6)
}

/// Returns `1` once after waking from sleep/return when `MediaCodec` must rebind to the surface.
///
/// # Safety
/// `handle` must be `0` or an active handle owned exclusively by the calling render thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeTakeStreamRebindNeeded(
    _env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder
            .session_mut()
            .map_or(0, |s| u8::from(s.take_stream_rebind_needed()))
    }))
    .unwrap_or(0)
}

/// Returns a zero-personal-data diagnostics summary for Nightjar's built-in ProblemReport page
/// using the session's own late-frame count against `predicted_display_period` (H3).
///
/// # Safety
/// Must be called by the Android JVM with a valid `JNIEnv*` and an active session handle (or `0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_limelight_xr_OpenXrScreenBridge_nativeGetDiagnosticsSummary(
    env: JniEnvPtr,
    _class: JObject,
    handle: JLong,
) -> JString {
    if env.is_null() || handle == 0 {
        return std::ptr::null_mut();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &*(handle as usize as *const JniSessionBox) };
        let Some(session) = holder.session() else {
            return std::ptr::null_mut();
        };
        let text = session.diagnostics_summary(session.frames_late());
        if text.is_empty() {
            return std::ptr::null_mut();
        }
        // SAFETY: `env` comes from the JVM calling this JNI method.
        unsafe { make_java_string(env, &text) }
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
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        let Some(session) = holder.session_mut() else {
            return 0;
        };
        match session.tick_frame() {
            Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) | Err(_) => 0,
            Ok(_) => 1,
        }
    }))
    .unwrap_or(0)
}

/// Tears down the OpenXR session, swapchain, instance, and JNI global references.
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
        drop(unsafe { Box::from_raw(handle as usize as *mut JniSessionBox) });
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
            offset_of!(JniNativeInterface, new_global_ref),
            21 * ptr_size
        );
        assert_eq!(
            offset_of!(JniNativeInterface, delete_global_ref),
            22 * ptr_size
        );
        assert_eq!(
            offset_of!(JniNativeInterface, delete_local_ref),
            23 * ptr_size
        );
        assert_eq!(offset_of!(JniNativeInterface, new_local_ref), 25 * ptr_size);
        assert_eq!(
            offset_of!(JniNativeInterface, new_string_utf),
            167 * ptr_size
        );
        assert_eq!(
            offset_of!(JniNativeInterface, set_int_array_region),
            211 * ptr_size
        );
        assert_eq!(offset_of!(JniNativeInterface, get_java_vm), 219 * ptr_size);

        assert_eq!(
            offset_of!(JniInvokeInterface, attach_current_thread),
            4 * ptr_size
        );
        assert_eq!(
            offset_of!(JniInvokeInterface, detach_current_thread),
            5 * ptr_size
        );
        assert_eq!(offset_of!(JniInvokeInterface, get_env), 6 * ptr_size);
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
