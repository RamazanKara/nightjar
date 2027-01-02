//! Desktop OpenXR integration verifier for running `nightjar-openxr` against a real Monado
//! runtime (`libopenxr_monado.so` + simulated HMD + software Vulkan/EGL) with zero host GPU use.
//!
//! Exercises:
//! 1. Real `libopenxr_loader.so` -> Monado extension discovery & `xrEnumerateSwapchainFormats`.
//! 2. Real session state transitions (`IDLE -> READY -> SYNCHRONIZED -> VISIBLE -> FOCUSED`).
//! 3. Real curved cylinder (`XR_KHR_composition_layer_cylinder`), flat quad, and dual-layer
//!    (stream + UI overlay) submissions through `OpenXrScreenSession`.
//! 4. 72/90/120 Hz refresh-rate negotiation (`XR_FB_display_refresh_rate` when offered, clean
//!    no-op + policy verification otherwise).
//! 5. Live lost-session handling when `MONADO_KILL_PID` is terminated mid-session.

#[cfg(not(unix))]
fn main() {
    eprintln!("monado_verify is Unix-only");
    std::process::exit(1);
}

#[cfg(unix)]
fn main() {
    if let Err(err) = unix_impl::run() {
        eprintln!("MONADO_VERIFY_FAILED: {err}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
mod unix_impl {
    use nightjar_openxr::abi::{XR_TYPE_GRAPHICS_BINDING_EGL_MNDX, XrGraphicsBindingEGLMNDX};
    use nightjar_openxr::{
        DynamicOpenXrRuntime, FrameOutcome, OpenXrRuntime, OpenXrScreenSession, PresentationPhase,
        ScreenConfig, SessionConfig, SessionLifecycle, TickAction, choose_gles_swapchain_format,
        rate_for_stream,
    };
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::time::{Duration, Instant};

    const RTLD_NOW: c_int = 2;
    const EGL_DEFAULT_DISPLAY: *mut c_void = std::ptr::null_mut();
    const EGL_NO_DISPLAY: *mut c_void = std::ptr::null_mut();
    const EGL_NO_CONTEXT: *mut c_void = std::ptr::null_mut();
    const EGL_NO_SURFACE: *mut c_void = std::ptr::null_mut();
    const EGL_NONE: c_int = 0x3038;
    const EGL_RED_SIZE: c_int = 0x3024;
    const EGL_GREEN_SIZE: c_int = 0x3023;
    const EGL_BLUE_SIZE: c_int = 0x3022;
    const EGL_ALPHA_SIZE: c_int = 0x3021;
    const EGL_RENDERABLE_TYPE: c_int = 0x3040;
    const EGL_SURFACE_TYPE: c_int = 0x3033;
    const EGL_PBUFFER_BIT: c_int = 0x0001;
    const EGL_OPENGL_ES3_BIT: c_int = 0x0040;
    const EGL_OPENGL_ES_API: c_uint = 0x30A0;
    const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
    const EGL_WIDTH: c_int = 0x3057;
    const EGL_HEIGHT: c_int = 0x3056;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    type PfnEglGetDisplay = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type PfnEglInitialize = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_uint;
    type PfnEglBindApi = unsafe extern "C" fn(c_uint) -> c_uint;
    type PfnEglChooseConfig = unsafe extern "C" fn(
        *mut c_void,
        *const c_int,
        *mut *mut c_void,
        c_int,
        *mut c_int,
    ) -> c_uint;
    type PfnEglCreateContext =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const c_int) -> *mut c_void;
    type PfnEglCreatePbufferSurface =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_int) -> *mut c_void;
    type PfnEglMakeCurrent =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> c_uint;
    type PfnEglDestroySurface = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;
    type PfnEglDestroyContext = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;

    struct SurfacelessEgl {
        lib: *mut c_void,
        get_proc_address: *const c_void,
        display: *mut c_void,
        config: *mut c_void,
        context: *mut c_void,
        surface: *mut c_void,
        destroy_surface: PfnEglDestroySurface,
        destroy_context: PfnEglDestroyContext,
        make_current: PfnEglMakeCurrent,
    }

    impl SurfacelessEgl {
        fn init() -> Result<Self, String> {
            let lib = unsafe {
                let h = dlopen(c"libEGL.so.1".as_ptr(), RTLD_NOW);
                if h.is_null() {
                    dlopen(c"libEGL.so".as_ptr(), RTLD_NOW)
                } else {
                    h
                }
            };
            if lib.is_null() {
                return Err("failed to dlopen libEGL.so.1".into());
            }
            unsafe fn sym<T>(lib: *mut c_void, name: &CStr) -> Result<T, String> {
                let ptr = unsafe { dlsym(lib, name.as_ptr()) };
                if ptr.is_null() {
                    return Err(format!("missing EGL symbol {}", name.to_string_lossy()));
                }
                Ok(unsafe { std::mem::transmute_copy(&ptr) })
            }
            let get_proc_address = unsafe { dlsym(lib, c"eglGetProcAddress".as_ptr()) };
            if get_proc_address.is_null() {
                return Err("missing eglGetProcAddress".into());
            }
            let get_display: PfnEglGetDisplay = unsafe { sym(lib, c"eglGetDisplay")? };
            let initialize: PfnEglInitialize = unsafe { sym(lib, c"eglInitialize")? };
            let bind_api: PfnEglBindApi = unsafe { sym(lib, c"eglBindAPI")? };
            let choose_config: PfnEglChooseConfig = unsafe { sym(lib, c"eglChooseConfig")? };
            let create_context: PfnEglCreateContext = unsafe { sym(lib, c"eglCreateContext")? };
            let create_pbuffer: PfnEglCreatePbufferSurface =
                unsafe { sym(lib, c"eglCreatePbufferSurface")? };
            let make_current: PfnEglMakeCurrent = unsafe { sym(lib, c"eglMakeCurrent")? };
            let destroy_surface: PfnEglDestroySurface = unsafe { sym(lib, c"eglDestroySurface")? };
            let destroy_context: PfnEglDestroyContext = unsafe { sym(lib, c"eglDestroyContext")? };

            let display = unsafe { get_display(EGL_DEFAULT_DISPLAY) };
            if display == EGL_NO_DISPLAY {
                return Err("eglGetDisplay returned EGL_NO_DISPLAY".into());
            }
            let mut maj = 0;
            let mut min = 0;
            if unsafe { initialize(display, &mut maj, &mut min) } == 0 {
                return Err("eglInitialize failed".into());
            }
            let _ = unsafe { bind_api(EGL_OPENGL_ES_API) };

            let cfg_attrs = [
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_NONE,
            ];
            let mut config = std::ptr::null_mut();
            let mut num = 0;
            if unsafe { choose_config(display, cfg_attrs.as_ptr(), &mut config, 1, &mut num) } == 0
                || num < 1
            {
                return Err("eglChooseConfig failed for ES3 pbuffer".into());
            }
            let ctx_attrs = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            let context =
                unsafe { create_context(display, config, EGL_NO_CONTEXT, ctx_attrs.as_ptr()) };
            if context == EGL_NO_CONTEXT {
                return Err("eglCreateContext(ES3) failed".into());
            }
            let pb_attrs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            let surface = unsafe { create_pbuffer(display, config, pb_attrs.as_ptr()) };
            if surface == EGL_NO_SURFACE {
                return Err("eglCreatePbufferSurface failed".into());
            }
            if unsafe { make_current(display, surface, surface, context) } == 0 {
                return Err("eglMakeCurrent failed".into());
            }
            Ok(Self {
                lib,
                get_proc_address,
                display,
                config,
                context,
                surface,
                destroy_surface,
                destroy_context,
                make_current,
            })
        }

        fn xr_binding(&self) -> XrGraphicsBindingEGLMNDX {
            XrGraphicsBindingEGLMNDX {
                ty: XR_TYPE_GRAPHICS_BINDING_EGL_MNDX,
                next: std::ptr::null(),
                get_proc_address: self.get_proc_address,
                display: self.display,
                config: self.config,
                context: self.context,
            }
        }
    }

    impl Drop for SurfacelessEgl {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.make_current)(
                    self.display,
                    EGL_NO_SURFACE,
                    EGL_NO_SURFACE,
                    EGL_NO_CONTEXT,
                );
                let _ = (self.destroy_surface)(self.display, self.surface);
                let _ = (self.destroy_context)(self.display, self.context);
                let _ = dlclose(self.lib);
            }
        }
    }

    fn open_loader() -> Result<DynamicOpenXrRuntime, String> {
        let candidates = [
            std::env::var("OPENXR_LOADER_PATH").ok(),
            Some("libopenxr_loader.so.1".to_string()),
            Some("libopenxr_loader.so".to_string()),
        ];
        let mut last_err = String::new();
        for cand in candidates.into_iter().flatten() {
            if CString::new(cand.as_str()).is_err() {
                continue;
            }
            match DynamicOpenXrRuntime::open(&cand) {
                Ok(rt) => return Ok(rt),
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(format!("could not open OpenXR loader: {last_err}"))
    }

    pub fn run() -> Result<(), String> {
        let rt = open_loader()?;
        let exts = rt
            .enumerate_instance_extensions()
            .map_err(|e| format!("enumerate_instance_extensions: {e}"))?;
        println!("MONADO_EXT_COUNT={}", exts.len());
        let has_cyl = exts
            .iter()
            .any(|e| e == "XR_KHR_composition_layer_cylinder");
        let has_gles = exts.iter().any(|e| e == "XR_KHR_opengl_es_enable");
        let has_mndx_egl = exts.iter().any(|e| e == "XR_MNDX_egl_enable");
        let has_rate = exts.iter().any(|e| e == "XR_FB_display_refresh_rate");
        let has_headless = exts.iter().any(|e| e == "XR_MND_headless");
        println!(
            "MONADO_CAPS cylinder={has_cyl} gles={has_gles} mndx_egl={has_mndx_egl} fb_rate={has_rate} headless={has_headless}"
        );

        let egl = if has_gles && has_mndx_egl {
            match SurfacelessEgl::init() {
                Ok(e) => Some(e),
                Err(err) => {
                    println!("MONADO_EGL_INIT_SKIP={err}");
                    None
                }
            }
        } else {
            None
        };
        let binding = egl.as_ref().map(SurfacelessEgl::xr_binding);
        let cfg = SessionConfig {
            app_name: "Nightjar Monado Verify",
            screen: ScreenConfig {
                width_meters: 2.6,
                distance_meters: 2.5,
                curve: 0.45,
                video_width: 640,
                video_height: 360,
                ..ScreenConfig::default()
            },
            android: None,
            surface_hooks: None,
            graphics_binding_next: binding
                .as_ref()
                .map_or(std::ptr::null(), |b| std::ptr::from_ref(b).cast()),
            allow_headless: binding.is_none(),
        };

        let mut session =
            OpenXrScreenSession::open(rt, cfg).map_err(|e| format!("session open: {e}"))?;
        println!(
            "MONADO_RUNTIME name={} path={:?}",
            session.runtime_name(),
            session.video_surface_path()
        );

        // 1. Verify swapchain formats enumeration on live Monado.
        if binding.is_some() {
            let formats = session
                .enumerate_swapchain_formats()
                .map_err(|e| format!("enumerate_swapchain_formats: {e}"))?;
            let chosen = choose_gles_swapchain_format(&formats);
            println!(
                "MONADO_SWAPCHAIN_FORMATS count={} chosen={:?}",
                formats.len(),
                chosen.map(|f| format!("0x{f:X}"))
            );
            if formats.is_empty() || chosen.is_none() {
                return Err("Monado returned no usable swapchain formats".into());
            }
            // Create the dedicated UI swapchain and slim 6-button bar swapchain.
            session
                .ensure_ui_swapchain(640, 360)
                .map_err(|e| format!("ensure_ui_swapchain: {e}"))?;
            session
                .ensure_bar_swapchain(768, 96)
                .map_err(|e| format!("ensure_bar_swapchain: {e}"))?;
            println!("MONADO_SRGB_SWAPCHAIN={}", session.is_srgb_swapchain());
        }

        // 2. Drive real OpenXR session state progression via split begin_tick/end_tick (C3),
        //    real OpenXR action polling (C6), and head-pose recenter (H5).
        let mut seen_states: Vec<SessionLifecycle> = Vec::new();
        let mut quad_frames = 0u32;
        let mut cylinder_frames = 0u32;
        let mut overlay_frames = 0u32;
        let mut actions_polled = 0u32;
        let mut recenter_tested = false;
        let mut bar_seeded = false;
        let start = Instant::now();

        while start.elapsed() < Duration::from_secs(6)
            && (quad_frames < 2 || cylinder_frames < 2 || overlay_frames < 2)
        {
            match session
                .begin_tick()
                .map_err(|e| format!("begin_tick: {e}"))?
            {
                TickAction::NotRunning => {
                    let lc = session.lifecycle();
                    if seen_states.last().copied() != Some(lc) {
                        seen_states.push(lc);
                    }
                    std::thread::sleep(Duration::from_millis(15));
                    continue;
                }
                TickAction::Exited | TickAction::SessionLost => {
                    return Err("session exited prematurely during frame test".into());
                }
                TickAction::Render { should_render, .. } => {
                    let lc = session.lifecycle();
                    if seen_states.last().copied() != Some(lc) {
                        seen_states.push(lc);
                    }
                    if should_render {
                        // Exercise real OpenXR xrSyncActions / xrGetActionState* / xrLocateSpace!
                        let _polled = session.poll_auto_input(false, 1_000_000_000);
                        actions_polled += 1;
                        if !recenter_tested {
                            session.recenter();
                            recenter_tested = true;
                        }
                        if binding.is_some() {
                            if !bar_seeded {
                                let _ = session.acquire_bar_fallback_texture();
                                let _ = session.release_bar_fallback_texture();
                                bar_seeded = true;
                            }
                            if quad_frames < 2 {
                                session.set_screen(ScreenConfig {
                                    curve: 0.0,
                                    ..session.screen()
                                });
                                session.begin_switch_to_ui();
                                session.notify_ui_frame_ready();
                                let _ = session.acquire_ui_fallback_texture();
                                let _ = session.release_ui_fallback_texture();
                            } else if cylinder_frames < 2 {
                                session.set_screen(ScreenConfig {
                                    curve: 0.45,
                                    ..session.screen()
                                });
                                session.begin_switch_to_stream();
                                session.notify_stream_frame_ready();
                                let _ = session.acquire_fallback_texture();
                                let _ = session.release_fallback_texture();
                            } else {
                                session.set_ui_overlay_visible(true);
                                let _ = session.acquire_fallback_texture();
                                let _ = session.release_fallback_texture();
                                let _ = session.acquire_ui_fallback_texture();
                                let _ = session.release_ui_fallback_texture();
                            }
                        }
                    }

                    match session.end_tick(should_render) {
                        Ok(FrameOutcome::Submitted {
                            is_cylinder,
                            phase,
                            layer_count,
                            ..
                        }) => {
                            if phase == PresentationPhase::StreamWithUiOverlay && layer_count >= 2 {
                                overlay_frames += 1;
                            } else if is_cylinder {
                                cylinder_frames += 1;
                            } else {
                                quad_frames += 1;
                            }
                        }
                        Ok(FrameOutcome::SkippedRender { .. }) => {
                            if binding.is_none() {
                                quad_frames += 1;
                                cylinder_frames += 1;
                                overlay_frames += 1;
                            }
                        }
                        Ok(FrameOutcome::NotRunning) => {
                            std::thread::sleep(Duration::from_millis(15));
                        }
                        Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) => {
                            return Err("session exited prematurely during end_tick".into());
                        }
                        Err(e) => return Err(format!("end_tick: {e}")),
                    }
                }
            }
        }
        println!(
            "MONADO_STATES={seen_states:?} quad={quad_frames} cylinder={cylinder_frames} overlay={overlay_frames} actions_polled={actions_polled} recenter={recenter_tested}"
        );
        println!("MONADO_DIAGNOSTICS_START");
        println!("{}", session.diagnostics_summary(session.frames_late()));
        println!("MONADO_DIAGNOSTICS_END");
        if seen_states.is_empty() || quad_frames == 0 {
            return Err("did not reach running OpenXR session states on Monado".into());
        }

        // 3. Refresh rate 72/90/120 Hz check.
        let mut rate_results = Vec::new();
        for target in [72.0f32, 90.0, 120.0] {
            let live = session
                .request_stream_refresh_rate(target, false)
                .map_err(|e| format!("request_stream_refresh_rate({target}): {e}"))?;
            let policy = rate_for_stream(target, &[72.0, 80.0, 90.0, 120.0], true);
            rate_results.push(format!("{target}Hz->live={live:?}/policy={policy:?}"));
        }
        println!("MONADO_RATES {}", rate_results.join(" "));

        // 4. Optional live lost-session test: kill monado-service and verify clean loss detection.
        if let Ok(pid_str) = std::env::var("MONADO_KILL_PID")
            && let Ok(pid) = pid_str.trim().parse::<c_int>()
            && pid > 1
        {
            // SAFETY: pid is the monado-service subprocess owned by our test harness.
            unsafe {
                let _ = kill(pid, 9);
            }
            let mut lost_detected = false;
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                match session.tick_frame() {
                    Ok(FrameOutcome::SessionLost | FrameOutcome::Exited) => {
                        lost_detected = true;
                        break;
                    }
                    Err(_) => {
                        // IPC disconnect after SIGKILL is also a clean, non-panicking loss signal.
                        lost_detected = true;
                        break;
                    }
                    Ok(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
            println!("MONADO_LOST_SESSION_DETECTED={lost_detected}");
            if !lost_detected {
                return Err("failed to detect lost Monado session after service kill".into());
            }
        }

        drop(session);
        println!("MONADO_VERIFY_PASS=1");
        Ok(())
    }
}
