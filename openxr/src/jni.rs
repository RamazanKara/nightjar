//! Minimal C-ABI JNI bridge (`libnightjar_openxr.so`) connecting
//! `com.limelight.xr.OpenXrScreenBridge` to [`OpenXrScreenSession`] and
//! [`crate::probe::run_probe_with_wait`].
//!
//! Promotes `Context`, `Activity`, and OpenXR `Surface` objects to JNI global references (C1),
//! and checks `GetObjectRefType` before calling `DeleteLocalRef` so runtimes returning a global
//! `Surface` reference (such as Google's Android XR emulator) never trigger an ART CheckJNI abort.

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
const JNI_LOCAL_REF_TYPE: c_int = 1;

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
    _reserved_5: [*const c_void; 12],
    pub get_object_ref_type: unsafe extern "C" fn(env: JniEnvPtr, obj: JObject) -> c_int,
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
static LOADER_APP_CONTEXT: OnceLock<usize> = OnceLock::new();

struct JniSessionBox {
    session: Option<LiveSession>,
    vm: JavaVmPtr,
    activity_global_ref: JObject,
}

impl Drop for JniSessionBox {
    fn drop(&mut self) {
        drop(self.session.take());
        if !self.activity_global_ref.is_null() {
            unsafe { delete_global_ref_via_vm(self.vm, self.activity_global_ref) };
            self.activity_global_ref = std::ptr::null_mut();
        }
    }
}

unsafe fn with_session<R: Default>(handle: JLong, f: impl FnOnce(&LiveSession) -> R) -> R {
    if handle == 0 {
        return R::default();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &*(handle as usize as *const JniSessionBox) };
        holder.session.as_ref().map_or_else(R::default, f)
    }))
    .unwrap_or_default()
}

unsafe fn with_session_mut<R: Default>(handle: JLong, f: impl FnOnce(&mut LiveSession) -> R) -> R {
    if handle == 0 {
        return R::default();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let holder = unsafe { &mut *(handle as usize as *mut JniSessionBox) };
        holder.session.as_mut().map_or_else(R::default, f)
    }))
    .unwrap_or_default()
}

unsafe fn with_jni_env<R>(vm: JavaVmPtr, f: impl FnOnce(JniEnvPtr) -> R) -> Option<R> {
    let invoke = (!vm.is_null())
        .then(|| unsafe { *vm })
        .filter(|p| !p.is_null())?;
    let mut raw_env: *mut c_void = std::ptr::null_mut();
    let rc = unsafe { ((*invoke).get_env)(vm, &mut raw_env, JNI_VERSION_1_6) };
    if rc == JNI_OK && !raw_env.is_null() {
        return Some(f(raw_env.cast()));
    }
    if rc == JNI_EDETACHED {
        let mut env: JniEnvPtr = std::ptr::null_mut();
        if unsafe { ((*invoke).attach_current_thread)(vm, &mut env, std::ptr::null_mut()) }
            == JNI_OK
            && !env.is_null()
        {
            let out = f(env);
            unsafe {
                let _ = ((*invoke).detach_current_thread)(vm);
            }
            return Some(out);
        }
    }
    None
}

unsafe fn call_ref_fn(
    env: JniEnvPtr,
    obj: JObject,
    pick: fn(&JniNativeInterface) -> unsafe extern "C" fn(JniEnvPtr, JObject) -> JObject,
) -> JObject {
    if env.is_null() || obj.is_null() {
        return std::ptr::null_mut();
    }
    let vtable = unsafe { *env };
    if vtable.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { (pick(&*vtable))(env, obj) }
    }
}

unsafe fn new_global_ref(env: JniEnvPtr, obj: JObject) -> JObject {
    unsafe { call_ref_fn(env, obj, |v| v.new_global_ref) }
}

unsafe fn new_local_ref(env: JniEnvPtr, obj: JObject) -> JObject {
    unsafe { call_ref_fn(env, obj, |v| v.new_local_ref) }
}

unsafe fn delete_global_ref_via_vm(vm: JavaVmPtr, global_ref: JObject) {
    if !vm.is_null() && !global_ref.is_null() {
        unsafe {
            let _ = with_jni_env(vm, |env| {
                let vtable = *env;
                if !vtable.is_null() {
                    ((*vtable).delete_global_ref)(env, global_ref);
                }
            });
        }
    }
}

fn promote_surface_global(vm_raw: *mut c_void, raw_surface: *mut c_void) -> *mut c_void {
    if vm_raw.is_null() || raw_surface.is_null() {
        return std::ptr::null_mut();
    }
    // Check GetObjectRefType before DeleteLocalRef: Google Android XR returns a global Surface
    // ref while Meta Quest / Monado return a local ref.
    unsafe {
        with_jni_env(vm_raw.cast(), |env| {
            let vtable = *env;
            if vtable.is_null() {
                return std::ptr::null_mut();
            }
            let global = ((*vtable).new_global_ref)(env, raw_surface);
            if ((*vtable).get_object_ref_type)(env, raw_surface) == JNI_LOCAL_REF_TYPE {
                ((*vtable).delete_local_ref)(env, raw_surface);
            }
            global
        })
        .unwrap_or(std::ptr::null_mut())
    }
}

fn release_surface_global(vm_raw: *mut c_void, global_surface: *mut c_void) {
    if !vm_raw.is_null() && !global_surface.is_null() {
        unsafe { delete_global_ref_via_vm(vm_raw.cast(), global_surface) };
    }
}

struct PreparedAndroid {
    vm: JavaVmPtr,
    loader_ctx: JObject,
    activity_global: JObject,
    binding: Option<XrGraphicsBindingOpenGLESAndroidKHR>,
}

unsafe fn prepare_android(
    env: JniEnvPtr,
    app_context: JObject,
    activity: JObject,
    egl_display: JLong,
    egl_config: JLong,
    egl_context: JLong,
) -> Result<PreparedAndroid, &'static str> {
    if env.is_null() || activity.is_null() {
        return Err("null_env_or_activity");
    }
    let vtable = unsafe { *env };
    if vtable.is_null() {
        return Err("null_vtable");
    }
    let mut vm: JavaVmPtr = std::ptr::null_mut();
    if unsafe { ((*vtable).get_java_vm)(env, &mut vm) } != JNI_OK || vm.is_null() {
        return Err("GetJavaVM_failed");
    }
    let loader_src = if app_context.is_null() {
        activity
    } else {
        app_context
    };
    let loader_ctx = if let Some(&addr) = LOADER_APP_CONTEXT.get() {
        addr as JObject
    } else {
        let g = unsafe { new_global_ref(env, loader_src) };
        if g.is_null() {
            return Err("global_ctx_failed");
        }
        match LOADER_APP_CONTEXT.set(g as usize) {
            Ok(()) => g,
            Err(_) => {
                unsafe { ((*vtable).delete_global_ref)(env, g) };
                LOADER_APP_CONTEXT
                    .get()
                    .map(|&a| a as JObject)
                    .ok_or("global_ctx_failed")?
            }
        }
    };
    let activity_global = unsafe { new_global_ref(env, activity) };
    if activity_global.is_null() {
        return Err("global_act_failed");
    }
    let binding = (egl_display != 0 && egl_config != 0 && egl_context != 0).then_some(
        XrGraphicsBindingOpenGLESAndroidKHR {
            ty: XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR,
            next: std::ptr::null(),
            display: egl_display as usize as *mut c_void,
            config: egl_config as usize as *mut c_void,
            context: egl_context as usize as *mut c_void,
        },
    );
    Ok(PreparedAndroid {
        vm,
        loader_ctx,
        activity_global,
        binding,
    })
}

impl PreparedAndroid {
    fn session_config(&self, app_name: &'static str, screen: ScreenConfig) -> SessionConfig {
        SessionConfig {
            app_name,
            screen,
            android: Some(AndroidInit {
                application_vm: self.vm.cast(),
                loader_context: self.loader_ctx,
                activity: self.activity_global,
            }),
            surface_hooks: Some(SurfaceRefHooks {
                vm: self.vm.cast(),
                promote_global: promote_surface_global,
                release_global: release_surface_global,
            }),
            graphics_binding_next: self
                .binding
                .as_ref()
                .map_or(std::ptr::null(), |b| std::ptr::from_ref(b).cast()),
            allow_headless: false,
        }
    }
}

unsafe fn make_java_string(env: JniEnvPtr, text: &str) -> JString {
    if env.is_null() {
        return std::ptr::null_mut();
    }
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
    CString::new(ascii).map_or(std::ptr::null_mut(), |c| unsafe {
        ((*vtable).new_string_utf)(env, c.as_ptr())
    })
}

#[cfg(unix)]
fn clear_gles_probe_texture(tex_id: u32) {
    if tex_id == 0 {
        return;
    }
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }
    unsafe {
        let lib = dlopen(c"libGLESv2.so".as_ptr(), 2);
        if lib.is_null() {
            return;
        }
        let syms = [
            dlsym(lib, c"glGenFramebuffers".as_ptr()),
            dlsym(lib, c"glBindFramebuffer".as_ptr()),
            dlsym(lib, c"glFramebufferTexture2D".as_ptr()),
            dlsym(lib, c"glClearColor".as_ptr()),
            dlsym(lib, c"glClear".as_ptr()),
            dlsym(lib, c"glFinish".as_ptr()),
            dlsym(lib, c"glDeleteFramebuffers".as_ptr()),
        ];
        if !syms.iter().any(|p| p.is_null()) {
            let gl_gen: unsafe extern "C" fn(c_int, *mut u32) = std::mem::transmute(syms[0]);
            let gl_bind: unsafe extern "C" fn(u32, u32) = std::mem::transmute(syms[1]);
            let gl_att: unsafe extern "C" fn(u32, u32, u32, u32, c_int) =
                std::mem::transmute(syms[2]);
            let gl_col: unsafe extern "C" fn(f32, f32, f32, f32) = std::mem::transmute(syms[3]);
            let gl_clr: unsafe extern "C" fn(u32) = std::mem::transmute(syms[4]);
            let gl_fin: unsafe extern "C" fn() = std::mem::transmute(syms[5]);
            let gl_del: unsafe extern "C" fn(c_int, *const u32) = std::mem::transmute(syms[6]);
            let mut fbo = 0u32;
            gl_gen(1, &mut fbo);
            if fbo != 0 {
                gl_bind(0x8D40, fbo);
                gl_att(0x8D40, 0x8CE0, 0x0DE1, tex_id, 0);
                gl_col(0.08, 0.11, 0.16, 1.0);
                gl_clr(0x0000_4000);
                gl_fin();
                gl_bind(0x8D40, 0);
                gl_del(1, &fbo);
            }
        }
        let _ = dlclose(lib);
    }
}

#[cfg(not(unix))]
fn clear_gles_probe_texture(_tex_id: u32) {}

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

macro_rules! jni_export {
    ($name:ident ( $env:ident, $handle:ident $(, $arg:ident : $ty:ty )* ) -> $ret:ty $body:block) => {
        /// # Safety
        /// Called by the Android JVM with a valid `JNIEnv*` and a handle owned by the render thread.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            $env: JniEnvPtr,
            _class: JObject,
            $handle: JLong,
            $( $arg : $ty ),*
        ) -> $ret $body
    };
}

/// # Safety
/// Called by the Android JVM with a valid `JNIEnv*` and non-null `Context` / `Activity`.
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
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(prep) = (unsafe {
            prepare_android(
                env,
                app_context,
                activity,
                egl_display,
                egl_config,
                egl_context,
            )
        }) else {
            return 0;
        };
        let Ok(runtime) = DynamicOpenXrRuntime::open(DynamicOpenXrRuntime::DEFAULT_LIBRARY_NAME)
        else {
            unsafe { delete_global_ref_via_vm(prep.vm, prep.activity_global) };
            return 0;
        };
        let screen = ScreenConfig {
            width_meters,
            distance_meters,
            curve,
            video_width: video_width.max(1) as u32,
            video_height: video_height.max(1) as u32,
            ..ScreenConfig::default()
        };
        match OpenXrScreenSession::open(runtime, prep.session_config("Nightjar", screen)) {
            Ok(session) => Box::into_raw(Box::new(JniSessionBox {
                session: Some(session),
                vm: prep.vm,
                activity_global_ref: prep.activity_global,
            })) as usize as JLong,
            Err(_) => {
                unsafe { delete_global_ref_via_vm(prep.vm, prep.activity_global) };
                0
            }
        }
    }))
    .unwrap_or(0)
}

/// # Safety
/// Called by the Android JVM with a valid `JNIEnv*` and non-null `Context` / `Activity`.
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
        let prep = match unsafe {
            prepare_android(env, app_context, activity, egl_display, egl_config, egl_context)
        } {
            Ok(p) => p,
            Err(tag) => {
                return unsafe {
                    make_java_string(
                        env,
                        &format!("# Nightjar Headset Probe (no personal data)\nfailure: {tag}\n"),
                    )
                };
            }
        };
        let text = match DynamicOpenXrRuntime::open(DynamicOpenXrRuntime::DEFAULT_LIBRARY_NAME) {
            Ok(rt) => run_probe_with_wait(
                rt,
                prep.session_config("Nightjar Probe", ScreenConfig::default()),
                android_api_level.max(0) as u32,
                15,
                Duration::from_secs(5),
                clear_gles_probe_texture,
            )
            .format_report_file(),
            Err(err) => format!(
                "# Nightjar Headset Probe (no personal data)\napi_level: {}\npath: flat_window\nfailure: {err}\n",
                android_api_level.max(0)
            ),
        };
        unsafe {
            delete_global_ref_via_vm(prep.vm, prep.activity_global);
            make_java_string(env, &text)
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeGetSurface(env, h) -> JObject {
    if env.is_null() { std::ptr::null_mut() } else { unsafe { with_session(h, |s| new_local_ref(env, s.surface_ptr())) } }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeRecreateVideoSwapchain(env, h, w: JInt, ht: JInt) -> JObject {
    if env.is_null() { return std::ptr::null_mut(); }
    unsafe {
        with_session_mut(h, |s| {
            s.recreate_video_swapchain(w.max(1) as u32, ht.max(1) as u32)
                .map_or(std::ptr::null_mut(), |g| new_local_ref(env, g))
        })
    }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeIsGlesFallback(_env, h) -> JBoolean {
    unsafe { with_session(h, |s| u8::from(s.video_surface_path() == VideoSurfacePath::GlesSurfaceTextureFallback)) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeIsSrgbSwapchain(_env, h) -> JBoolean {
    unsafe { with_session(h, |s| u8::from(s.is_srgb_swapchain())) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeAcquireFallbackTexture(_env, h) -> JInt {
    unsafe { with_session_mut(h, |s| s.acquire_fallback_texture().unwrap_or(0) as JInt) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseFallbackTexture(_env, h) -> () {
    unsafe { with_session_mut(h, |s| { let _ = s.release_fallback_texture(); }) };
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeRequestRefreshRate(_env, h, fps: JFloat, pt: JBoolean) -> JFloat {
    unsafe { with_session_mut(h, |s| s.request_stream_refresh_rate(fps, pt != 0).ok().flatten().unwrap_or(0.0)) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeBeginTick(_env, h) -> JInt {
    unsafe {
        with_session_mut(h, |s| match s.begin_tick() {
            Ok(TickAction::NotRunning) => 1,
            Ok(TickAction::Render { should_render: false, .. }) => 2,
            Ok(TickAction::Render { should_render: true, .. }) => 3,
            Ok(TickAction::Exited | TickAction::SessionLost) | Err(_) => 0,
        })
    }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeEndTick(_env, h, render: JBoolean) -> JBoolean {
    unsafe {
        with_session_mut(h, |s| match s.end_tick(render != 0) {
            Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) | Err(_) => 0,
            Ok(_) => 1,
        })
    }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeTakeStoppingEvent(_env, h) -> JBoolean {
    unsafe { with_session_mut(h, |s| u8::from(s.take_stopping_event())) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeTakeStreamRebindNeeded(_env, h) -> JBoolean {
    unsafe { with_session_mut(h, |s| u8::from(s.take_stream_rebind_needed())) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeEnsureBarSurface(env, h, w: JInt, ht: JInt) -> JObject {
    if env.is_null() { return std::ptr::null_mut(); }
    unsafe {
        with_session_mut(h, |s| {
            s.ensure_bar_swapchain(w.max(1) as u32, ht.max(1) as u32)
                .map_or(std::ptr::null_mut(), |g| new_local_ref(env, g))
        })
    }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeAcquireBarFallbackTexture(_env, h) -> JInt {
    unsafe { with_session_mut(h, |s| s.acquire_bar_fallback_texture().unwrap_or(0) as JInt) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeReleaseBarFallbackTexture(_env, h) -> () {
    unsafe { with_session_mut(h, |s| { let _ = s.release_bar_fallback_texture(); }) };
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeGetLifecycleCode(_env, h) -> JInt {
    if h == 0 { return 6; }
    unsafe {
        with_session(h, |s| match s.lifecycle() {
            SessionLifecycle::Idle => 0,
            SessionLifecycle::Synchronized => 1,
            SessionLifecycle::Visible => 2,
            SessionLifecycle::Focused => 3,
            SessionLifecycle::Stopping => 4,
            SessionLifecycle::LossPending => 5,
            SessionLifecycle::Exiting => 6,
        })
    }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeSetVideoSize(_env, h, w: JInt, ht: JInt) -> () {
    unsafe { with_session_mut(h, |s| s.set_video_size(w.max(1) as u32, ht.max(1) as u32)) };
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeGetFramesSubmitted(_env, h) -> JLong {
    unsafe { with_session(h, |s| s.frames_submitted() as JLong) }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeGetDiagnosticsSummary(env, h) -> JString {
    if env.is_null() { return std::ptr::null_mut(); }
    unsafe {
        with_session(h, |s| {
            let text = s.diagnostics_summary(s.frames_late());
            if text.is_empty() { std::ptr::null_mut() } else { make_java_string(env, &text) }
        })
    }
});
jni_export!(Java_com_limelight_xr_OpenXrScreenBridge_nativeDestroy(_env, h) -> () {
    if h != 0 {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            drop(unsafe { Box::from_raw(h as usize as *mut JniSessionBox) });
        }));
    }
});

/// # Safety
/// `handle` must be `0` or an active handle owned by the calling render thread.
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
    unsafe {
        with_session_mut(handle, |s| {
            let mut next = s.screen();
            next.width_meters = width_meters;
            next.distance_meters = distance_meters;
            next.curve = curve;
            next.vertical_offset_meters = vertical_offset_meters;
            next.lock_mode = if head_locked != 0 {
                LockMode::HeadFollow
            } else {
                LockMode::RoomLocal
            };
            s.set_screen(next);
            let _ = s.set_passthrough_enabled(passthrough != 0);
        });
    }
}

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
    if env.is_null() || out_buf.is_null() {
        return 0;
    }
    unsafe {
        with_session_mut(handle, |s| {
            let res = s.poll_auto_input(external_gamepad_connected != 0, now_ns);
            let target_code = match res.target {
                InputTarget::Suppressed => 0,
                InputTarget::SlimBar(_) => 1,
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
            let scr = s.screen();
            let vals: [JInt; 20] = [
                target_code,
                source_code,
                bar_action_code(s.bar_hovered()),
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
                i32::from(s.is_passthrough_enabled()),
            ];
            let vtable = *env;
            if vtable.is_null() {
                return 0;
            }
            ((*vtable).set_int_array_region)(env, out_buf, 0, vals.len() as JInt, vals.as_ptr());
            1
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    static FAKE_REF_TYPE: AtomicI32 = AtomicI32::new(JNI_LOCAL_REF_TYPE);
    static DELETE_LOCAL_CALLS: AtomicUsize = AtomicUsize::new(0);
    static FAKE_ENV_PTR: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn f_id(_e: JniEnvPtr, o: JObject) -> JObject {
        o
    }
    unsafe extern "C" fn f_nop(_e: JniEnvPtr, _o: JObject) {}
    unsafe extern "C" fn f_del_local(_e: JniEnvPtr, _o: JObject) {
        DELETE_LOCAL_CALLS.fetch_add(1, Ordering::SeqCst);
    }
    unsafe extern "C" fn f_str(_e: JniEnvPtr, _b: *const c_char) -> JString {
        std::ptr::null_mut()
    }
    unsafe extern "C" fn f_ints(_e: JniEnvPtr, _a: JIntArray, _s: JInt, _l: JInt, _b: *const JInt) {
    }
    unsafe extern "C" fn f_vm(_e: JniEnvPtr, _v: *mut JavaVmPtr) -> c_int {
        JNI_OK
    }
    unsafe extern "C" fn f_ref_type(_e: JniEnvPtr, _o: JObject) -> c_int {
        FAKE_REF_TYPE.load(Ordering::SeqCst)
    }
    unsafe extern "C" fn f_att(_v: JavaVmPtr, _e: *mut JniEnvPtr, _a: *mut c_void) -> c_int {
        JNI_OK
    }
    unsafe extern "C" fn f_det(_v: JavaVmPtr) -> c_int {
        JNI_OK
    }
    unsafe extern "C" fn f_env(_v: JavaVmPtr, out: *mut *mut c_void, _ver: c_int) -> c_int {
        unsafe { *out = FAKE_ENV_PTR.load(Ordering::SeqCst) as *mut c_void };
        JNI_OK
    }

    #[test]
    fn jni_vtable_offsets_and_global_surface_ref_promotion_match_ndk29() {
        let p = std::mem::size_of::<*const c_void>();
        assert_eq!(offset_of!(JniNativeInterface, new_global_ref), 21 * p);
        assert_eq!(offset_of!(JniNativeInterface, delete_global_ref), 22 * p);
        assert_eq!(offset_of!(JniNativeInterface, delete_local_ref), 23 * p);
        assert_eq!(offset_of!(JniNativeInterface, new_local_ref), 25 * p);
        assert_eq!(offset_of!(JniNativeInterface, new_string_utf), 167 * p);
        assert_eq!(
            offset_of!(JniNativeInterface, set_int_array_region),
            211 * p
        );
        assert_eq!(offset_of!(JniNativeInterface, get_java_vm), 219 * p);
        assert_eq!(offset_of!(JniNativeInterface, get_object_ref_type), 232 * p);
        assert_eq!(offset_of!(JniInvokeInterface, attach_current_thread), 4 * p);
        assert_eq!(offset_of!(JniInvokeInterface, detach_current_thread), 5 * p);
        assert_eq!(offset_of!(JniInvokeInterface, get_env), 6 * p);

        let vtable = JniNativeInterface {
            _reserved_0: [std::ptr::null(); 21],
            new_global_ref: f_id,
            delete_global_ref: f_nop,
            delete_local_ref: f_del_local,
            _reserved_1: [std::ptr::null(); 1],
            new_local_ref: f_id,
            _reserved_2: [std::ptr::null(); 141],
            new_string_utf: f_str,
            _reserved_3: [std::ptr::null(); 43],
            set_int_array_region: f_ints,
            _reserved_4: [std::ptr::null(); 7],
            get_java_vm: f_vm,
            _reserved_5: [std::ptr::null(); 12],
            get_object_ref_type: f_ref_type,
        };
        let mut env_slot: *const JniNativeInterface = &vtable;
        let invoke = JniInvokeInterface {
            _reserved_0: [std::ptr::null(); 4],
            attach_current_thread: f_att,
            detach_current_thread: f_det,
            get_env: f_env,
        };
        let mut vm_slot: *const JniInvokeInterface = &invoke;
        FAKE_ENV_PTR.store(
            (&mut env_slot as *mut *const JniNativeInterface) as usize,
            Ordering::SeqCst,
        );
        let vm_raw = (&mut vm_slot as *mut *const JniInvokeInterface).cast::<c_void>();
        let surf = 0x1234usize as *mut c_void;

        // Global ref returned by Google Android XR must NOT be passed to DeleteLocalRef.
        DELETE_LOCAL_CALLS.store(0, Ordering::SeqCst);
        FAKE_REF_TYPE.store(2, Ordering::SeqCst);
        assert_eq!(promote_surface_global(vm_raw, surf), surf);
        assert_eq!(DELETE_LOCAL_CALLS.load(Ordering::SeqCst), 0);

        // Local ref returned by Meta Quest / Monado MUST be passed to DeleteLocalRef.
        FAKE_REF_TYPE.store(JNI_LOCAL_REF_TYPE, Ordering::SeqCst);
        assert_eq!(promote_surface_global(vm_raw, surf), surf);
        assert_eq!(DELETE_LOCAL_CALLS.load(Ordering::SeqCst), 1);

        unsafe {
            assert_eq!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeBeginTick(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0
                ),
                0
            );
            assert_eq!(
                Java_com_limelight_xr_OpenXrScreenBridge_nativeGetLifecycleCode(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0
                ),
                6
            );
            Java_com_limelight_xr_OpenXrScreenBridge_nativeDestroy(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            );
        }
    }
}
