//! Desktop OpenXR integration verifier for running `nightjar-openxr` against a real Monado
//! runtime (`libopenxr_monado.so` + simulated HMD + software Vulkan/EGL) with zero host GPU use.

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
        DynamicOpenXrRuntime, FrameOutcome, OpenXrRuntime, OpenXrScreenSession, ScreenConfig,
        SessionConfig, SessionLifecycle, TickAction, choose_gles_swapchain_format, rate_for_stream,
    };
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    struct SurfacelessEgl {
        lib: *mut c_void,
        get_proc_address: *const c_void,
        display: *mut c_void,
        config: *mut c_void,
        context: *mut c_void,
        surface: *mut c_void,
        destroy_surface: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint,
        destroy_context: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint,
        make_current:
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> c_uint,
    }

    impl SurfacelessEgl {
        fn init() -> Result<Self, String> {
            let lib = unsafe {
                let h = dlopen(c"libEGL.so.1".as_ptr(), 2);
                if h.is_null() {
                    dlopen(c"libEGL.so".as_ptr(), 2)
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
                    return Err(format!("missing {}", name.to_string_lossy()));
                }
                Ok(unsafe { std::mem::transmute_copy(&ptr) })
            }
            let get_proc_address = unsafe { dlsym(lib, c"eglGetProcAddress".as_ptr()) };
            let get_display: unsafe extern "C" fn(*mut c_void) -> *mut c_void =
                unsafe { sym(lib, c"eglGetDisplay")? };
            let initialize: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_uint =
                unsafe { sym(lib, c"eglInitialize")? };
            let bind_api: unsafe extern "C" fn(c_uint) -> c_uint =
                unsafe { sym(lib, c"eglBindAPI")? };
            let choose_cfg: unsafe extern "C" fn(
                *mut c_void,
                *const c_int,
                *mut *mut c_void,
                c_int,
                *mut c_int,
            ) -> c_uint = unsafe { sym(lib, c"eglChooseConfig")? };
            let create_ctx: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *const c_int,
            ) -> *mut c_void = unsafe { sym(lib, c"eglCreateContext")? };
            let create_pb: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *const c_int,
            ) -> *mut c_void = unsafe { sym(lib, c"eglCreatePbufferSurface")? };
            let make_current: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
            ) -> c_uint = unsafe { sym(lib, c"eglMakeCurrent")? };
            let destroy_surface = unsafe { sym(lib, c"eglDestroySurface")? };
            let destroy_context = unsafe { sym(lib, c"eglDestroyContext")? };

            let display = unsafe { get_display(std::ptr::null_mut()) };
            let (mut maj, mut min) = (0, 0);
            if display.is_null() || unsafe { initialize(display, &mut maj, &mut min) } == 0 {
                return Err("eglInitialize failed".into());
            }
            let _ = unsafe { bind_api(0x30A0) };
            let cfg_attrs = [
                0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3040, 0x40, 0x3033, 0x1, 0x3038,
            ];
            let (mut config, mut num) = (std::ptr::null_mut(), 0);
            if unsafe { choose_cfg(display, cfg_attrs.as_ptr(), &mut config, 1, &mut num) } == 0
                || num < 1
            {
                return Err("eglChooseConfig failed".into());
            }
            let context = unsafe {
                create_ctx(
                    display,
                    config,
                    std::ptr::null_mut(),
                    [0x3098, 3, 0x3038].as_ptr(),
                )
            };
            let surface =
                unsafe { create_pb(display, config, [0x3057, 1, 0x3056, 1, 0x3038].as_ptr()) };
            if context.is_null()
                || surface.is_null()
                || unsafe { make_current(display, surface, surface, context) } == 0
            {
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
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                let _ = (self.destroy_surface)(self.display, self.surface);
                let _ = (self.destroy_context)(self.display, self.context);
                let _ = dlclose(self.lib);
            }
        }
    }

    fn open_loader() -> Result<DynamicOpenXrRuntime, String> {
        let mut last = String::new();
        for cand in [
            std::env::var("OPENXR_LOADER_PATH").ok(),
            Some("libopenxr_loader.so.1".into()),
            Some("libopenxr_loader.so".into()),
        ]
        .into_iter()
        .flatten()
        {
            if CString::new(cand.as_str()).is_err() {
                continue;
            }
            match DynamicOpenXrRuntime::open(&cand) {
                Ok(rt) => return Ok(rt),
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!("could not open OpenXR loader: {last}"))
    }

    pub fn run() -> Result<(), String> {
        let rt = open_loader()?;
        let exts = rt
            .enumerate_instance_extensions()
            .map_err(|e| format!("enum_exts: {e}"))?;
        let has = |n: &str| exts.iter().any(|e| e == n);
        println!(
            "MONADO_EXT_COUNT={} cylinder={} gles={} mndx_egl={} fb_rate={} headless={}",
            exts.len(),
            has("XR_KHR_composition_layer_cylinder"),
            has("XR_KHR_opengl_es_enable"),
            has("XR_MNDX_egl_enable"),
            has("XR_FB_display_refresh_rate"),
            has("XR_MND_headless")
        );

        let egl = (has("XR_KHR_opengl_es_enable") && has("XR_MNDX_egl_enable"))
            .then(|| SurfacelessEgl::init().ok())
            .flatten();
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

        if binding.is_some() {
            let formats = session
                .enumerate_swapchain_formats()
                .map_err(|e| format!("formats: {e}"))?;
            let chosen = choose_gles_swapchain_format(&formats);
            println!(
                "MONADO_SWAPCHAIN_FORMATS count={} chosen={:?} srgb={}",
                formats.len(),
                chosen.map(|f| format!("0x{f:X}")),
                session.is_srgb_swapchain()
            );
            if formats.is_empty() || chosen.is_none() {
                return Err("no usable swapchain formats".into());
            }
            session
                .ensure_bar_swapchain(768, 96)
                .map_err(|e| format!("bar_swapchain: {e}"))?;
        }

        let (mut seen_states, mut quad_frames, mut cyl_frames, mut actions_polled) =
            (Vec::<SessionLifecycle>::new(), 0u32, 0u32, 0u32);
        let (mut recenter_ok, mut bar_seeded, start) = (false, false, Instant::now());
        while start.elapsed() < Duration::from_secs(6) && (quad_frames < 2 || cyl_frames < 2) {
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
                }
                TickAction::Exited | TickAction::SessionLost => return Err("premature exit".into()),
                TickAction::Render { should_render, .. } => {
                    let lc = session.lifecycle();
                    if seen_states.last().copied() != Some(lc) {
                        seen_states.push(lc);
                    }
                    if should_render {
                        let _ = session.poll_auto_input(false, 1_000_000_000);
                        actions_polled += 1;
                        if !recenter_ok {
                            session.recenter();
                            recenter_ok = true;
                        }
                        if binding.is_some() {
                            if !bar_seeded {
                                let _ = session.acquire_bar_fallback_texture();
                                let _ = session.release_bar_fallback_texture();
                                bar_seeded = true;
                            }
                            let want_curve = if quad_frames < 2 { 0.0 } else { 0.45 };
                            session.set_screen(ScreenConfig {
                                curve: want_curve,
                                ..session.screen()
                            });
                            let _ = session.acquire_fallback_texture();
                            let _ = session.release_fallback_texture();
                        }
                    }
                    match session
                        .end_tick(should_render)
                        .map_err(|e| format!("end_tick: {e}"))?
                    {
                        FrameOutcome::Submitted {
                            is_cylinder: true, ..
                        } => cyl_frames += 1,
                        FrameOutcome::Submitted {
                            is_cylinder: false, ..
                        } => quad_frames += 1,
                        FrameOutcome::SkippedRender { .. } if binding.is_none() => {
                            quad_frames += 1;
                            cyl_frames += 1;
                        }
                        FrameOutcome::Exited | FrameOutcome::SessionLost => {
                            return Err("premature end_tick exit".into());
                        }
                        _ => {}
                    }
                }
            }
        }
        println!(
            "MONADO_STATES={seen_states:?} quad={quad_frames} cylinder={cyl_frames} actions_polled={actions_polled} recenter={recenter_ok}"
        );
        println!(
            "MONADO_DIAGNOSTICS\n{}",
            session.diagnostics_summary(session.frames_late())
        );
        if seen_states.is_empty() || quad_frames == 0 {
            return Err("failed to render on Monado".into());
        }

        let rates: Vec<String> = [72.0f32, 90.0, 120.0]
            .iter()
            .map(|&t| {
                let live = session.request_stream_refresh_rate(t, false).ok().flatten();
                let pol = rate_for_stream(t, &[72.0, 80.0, 90.0, 120.0], true);
                format!("{t}Hz->live={live:?}/policy={pol:?}")
            })
            .collect();
        println!("MONADO_RATES {}", rates.join(" "));

        if let Ok(pid_str) = std::env::var("MONADO_KILL_PID")
            && let Ok(pid) = pid_str.trim().parse::<c_int>()
            && pid > 1
        {
            unsafe {
                let _ = kill(pid, 9);
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut lost = false;
            while Instant::now() < deadline {
                match session.tick_frame() {
                    Ok(FrameOutcome::SessionLost | FrameOutcome::Exited) | Err(_) => {
                        lost = true;
                        break;
                    }
                    Ok(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
            println!("MONADO_LOST_SESSION_DETECTED={lost}");
            if !lost {
                return Err("failed to detect lost Monado session".into());
            }
        }
        drop(session);
        println!("MONADO_VERIFY_PASS=1");
        Ok(())
    }
}
