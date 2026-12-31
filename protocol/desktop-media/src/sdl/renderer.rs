//! SDL3 renderer creation, HDR output selection, device-loss remake, and backend queries.

use std::ffi::{c_char, CStr};

use sdl3_sys::everything::*;

/// The renderer's backend name ("direct3d11", "opengl", ...).
pub fn renderer_name(renderer: *mut SDL_Renderer) -> String {
    // SAFETY: a live renderer; the name is a static string.
    unsafe {
        let name = SDL_GetRendererName(renderer);
        if name.is_null() {
            return String::new();
        }
        CStr::from_ptr(name).to_string_lossy().into_owned()
    }
}

/// Whether the renderer's backend is `name`, without `renderer_name`'s String.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    allow(dead_code)
)]
pub fn renderer_is(renderer: *mut SDL_Renderer, name: &str) -> bool {
    // SAFETY: a live renderer; the name is a static string.
    unsafe {
        let backend = SDL_GetRendererName(renderer);
        !backend.is_null() && CStr::from_ptr(backend).to_bytes() == name.as_bytes()
    }
}

pub fn renderer_pointer(renderer: *mut SDL_Renderer, name: *const c_char) -> *mut std::ffi::c_void {
    // SAFETY: a live renderer and a property name constant.
    unsafe { SDL_GetPointerProperty(SDL_GetRendererProperties(renderer), name, std::ptr::null_mut()) }
}

/// The renderer, its GPU and the GPU's driver as far as the renderer tells them, on one line:
/// what a GPU or driver update changes (the live glass's crash guard keys on it). SDL's GPU
/// renderer names its device and driver (Vulkan's driverVersion and driverInfo), Direct3D 11 its
/// adapter's PCI ids and user-mode driver version, OpenGL its GL_VENDOR, GL_RENDERER and
/// GL_VERSION. macOS, whose GPU drivers come with the system, adds the system's build.
pub fn renderer_driver(renderer: *mut SDL_Renderer) -> String {
    let mut parts = vec![renderer_name(renderer)];
    let gpu = renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast::<SDL_GPUDevice>();
    if !gpu.is_null() {
        // SAFETY: the renderer's live GPU device.
        let device = unsafe { SDL_GetGPUDeviceProperties(gpu) };
        for key in [SDL_PROP_GPU_DEVICE_NAME_STRING, SDL_PROP_GPU_DEVICE_DRIVER_NAME_STRING, SDL_PROP_GPU_DEVICE_DRIVER_VERSION_STRING, SDL_PROP_GPU_DEVICE_DRIVER_INFO_STRING] {
            // SAFETY: the device's properties and a property name constant; SDL keeps the string.
            parts.push(unsafe { c_text(SDL_GetStringProperty(device, key, std::ptr::null())) });
        }
    }
    #[cfg(windows)]
    {
        let d3d11 = renderer_pointer(renderer, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
        if !d3d11.is_null() {
            parts.extend(crate::gpu_adapters::renderer_driver(d3d11));
        }
    }
    if renderer_is(renderer, "opengl") || renderer_is(renderer, "opengles2") {
        parts.extend(gl_strings());
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    parts.extend(macos_build());
    one_line(&parts)
}

/// The Vulkan driver's driverInfo of `renderer`'s GPU device ("Mesa 26.3.1"), empty without one.
#[cfg(target_os = "linux")]
fn gpu_driver_info(renderer: *mut SDL_Renderer) -> String {
    let gpu = renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast::<SDL_GPUDevice>();
    if gpu.is_null() {
        return String::new();
    }
    // SAFETY: the renderer's live GPU device and a property name constant; SDL keeps the string.
    unsafe { c_text(SDL_GetStringProperty(SDL_GetGPUDeviceProperties(gpu), SDL_PROP_GPU_DEVICE_DRIVER_INFO_STRING, std::ptr::null())) }
}

/// `parts` on one line with single spaces: a driver's own text can hold newlines
/// (`SDL_PROP_GPU_DEVICE_DRIVER_INFO_STRING`), which the guard's file keeps as spaces.
fn one_line(parts: &[String]) -> String {
    parts.iter().flat_map(|part| part.split_whitespace()).collect::<Vec<_>>().join(" ")
}

/// A C string SDL or the driver keeps, or nothing for null.
///
/// # Safety
/// `text` is null or a NUL-terminated string that outlives the call.
unsafe fn c_text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: caller guarantees a NUL-terminated string.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

/// GL_VENDOR, GL_RENDERER and GL_VERSION of the OpenGL context current on this thread (the
/// renderer's, on the thread that draws with it); nothing when there is none.
fn gl_strings() -> Vec<String> {
    // SAFETY: SDL's loader for the GL library the renderer loaded.
    let Some(get) = (unsafe { SDL_GL_GetProcAddress(c"glGetString".as_ptr()) }) else { return Vec::new() };
    // SAFETY: glGetString takes a GLenum and returns a static string, or null without a context.
    let get_string = unsafe { std::mem::transmute::<unsafe extern "C" fn(), unsafe extern "system" fn(u32) -> *const c_char>(get) };
    const GL_VENDOR: u32 = 0x1F00;
    const GL_RENDERER: u32 = 0x1F01;
    const GL_VERSION: u32 = 0x1F02;
    // SAFETY: as above; the strings belong to the context.
    [GL_VENDOR, GL_RENDERER, GL_VERSION].into_iter().map(|name| unsafe { c_text(get_string(name)) }).collect()
}

/// The macOS / iOS build (`kern.osversion`), which its GPU drivers come with.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn macos_build() -> Option<String> {
    let mut text = [0u8; 64];
    let mut len = text.len();
    // SAFETY: a sysctl name constant and a buffer of `len` bytes, which sysctl may fill.
    let read = unsafe { libc::sysctlbyname(c"kern.osversion".as_ptr(), text.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    (read == 0).then(|| String::from_utf8_lossy(&text[..len.min(text.len())]).trim_end_matches('\0').to_owned())
}

/// Makes Windows' renderer again on `window` after its device was lost (`App::recover_renderer`),
/// in the colorspace the old one had (`linear`: scRGB, `create_renderer_with`'s `gpu`). While the
/// driver restarts a try can fail, fall to another of SDL's renderers or to SDR: a try that is not
/// of `kind` in that colorspace goes, and the next follows 250 ms later, until `patience` has
/// passed; then whatever SDL makes is kept (null: none). The window keeps answering meanwhile.
#[cfg(windows)]
pub fn remake_renderer(window: *mut SDL_Window, linear: bool, kind: &str, patience: std::time::Duration) -> *mut SDL_Renderer {
    let begun = std::time::Instant::now();
    let mut tries = 0u32;
    loop {
        let made = create_renderer_with(window, linear, false);
        tries += 1;
        let name = (!made.is_null()).then(|| renderer_name(made));
        let made_linear = !made.is_null() && renderer_linear(made);
        if remake_keeps(name.as_deref(), made_linear == linear, kind, begun.elapsed() >= patience) {
            if tries > 1 {
                eprintln!("nightjar: the renderer was made again at try {tries}, after {} ms", begun.elapsed().as_millis());
            }
            return made;
        }
        if tries == 1 {
            let what = name.map_or_else(|| format!("failed ({})", super::error()), |name| format!("made {name:?}, scRGB {made_linear}"));
            eprintln!("nightjar: making the {kind:?} renderer again {what}; trying again while the driver restarts");
        }
        if !made.is_null() {
            // SAFETY: the renderer just made, nothing on it.
            let _ = unsafe { destroy_renderer(made) };
        }
        // SAFETY: on the main thread. A window that stops answering for 5 s is "not responding".
        unsafe {
            SDL_PumpEvents();
            SDL_Delay(250);
        }
    }
}

/// Whether `remake_renderer` keeps what a try made (`made`: the renderer's name, None for none):
/// the kind the lost one was (`kind`) in its colorspace (`space_kept`), or once its patience is
/// out (`out_of_time`) whatever it is.
#[cfg(any(windows, test, feature = "test-support"))]
pub fn remake_keeps(made: Option<&str>, space_kept: bool, kind: &str, out_of_time: bool) -> bool {
    (made == Some(kind) && space_kept) || out_of_time
}

/// Whether `renderer` draws in scRGB (`SDL_COLORSPACE_SRGB_LINEAR`), as one made for the GPU
/// renderer's start is.
#[cfg(any(windows, target_os = "macos", target_os = "ios"))]
pub fn renderer_linear(renderer: *mut SDL_Renderer) -> bool {
    // SAFETY: a live renderer; the call only reads its properties.
    let space = unsafe { SDL_GetNumberProperty(SDL_GetRendererProperties(renderer), SDL_PROP_RENDERER_OUTPUT_COLORSPACE_NUMBER, 0) };
    space == i64::from(SDL_COLORSPACE_SRGB_LINEAR.0)
}

/// The Metal layer of a live SDR `renderer`. None for an HDR one, whose layer SDL sets up, and for
/// SDL's GPU renderer, which has a layer of its own.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn sdr_layer(renderer: *mut SDL_Renderer) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
    // SAFETY: a live renderer.
    let layer = std::ptr::NonNull::new(unsafe { SDL_GetRenderMetalLayer(renderer) })?;
    (!renderer_linear(renderer)).then_some(layer)
}

/// The middle of a display in SDL's global points, by which CoreGraphics finds it too.
#[cfg(target_os = "macos")]
pub fn display_middle(display: SDL_DisplayID) -> Option<(f64, f64)> {
    let mut bounds = SDL_Rect::default();
    // SAFETY: a display query with a valid out-pointer.
    unsafe { SDL_GetDisplayBounds(display, &mut bounds) }.then(|| {
        (
            f64::from(bounds.x) + f64::from(bounds.w) / 2.0,
            f64::from(bounds.y) + f64::from(bounds.h) / 2.0,
        )
    })
}

/// Has an SDR picture's Metal layer name the color space of the display its window is on, where that
/// is done (`mac_color_space::NAMED`), with a line in the log for every change. A display that tells
/// none leaves the layer without a name: the last display's would change the colors.
#[cfg(target_os = "macos")]
pub fn follow_display_colors(renderer: *mut SDL_Renderer) {
    use crate::mac_color_space::{ColorSpace, NAMED};
    if !NAMED {
        return;
    }
    let Some(layer) = sdr_layer(renderer) else {
        return;
    };
    // SAFETY: a live renderer on the main thread, which draws into its layer.
    unsafe {
        let display = SDL_GetDisplayForWindow(SDL_GetRenderWindow(renderer));
        let wanted = display_middle(display).and_then(|(x, y)| ColorSpace::of_display_at(x, y));
        if ColorSpace::of_layer(layer) != wanted {
            ColorSpace::set(wanted.as_ref(), layer);
            let name = wanted.map_or_else(|| "none".to_owned(), |space| space.name());
            eprintln!("nightjar: the picture has its display's color space: {name}");
        }
    }
}

/// Reclaims any deferred timed-out native Vulkan decode sessions attached to `renderer`'s shared
/// GPU device. Returns `true` when the device has no unresolved deferred decode resources and is
/// safe to destroy.
///
/// # Safety
/// `renderer` is live.
pub unsafe fn reclaim_renderer_device(renderer: *mut SDL_Renderer) -> bool {
    #[cfg(target_os = "linux")]
    {
        let gpu = renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER)
            .cast::<SDL_GPUDevice>();
        if !gpu.is_null() {
            // SAFETY: `renderer` is live per our caller contract, so its GPU device is live too.
            if let Ok(sdl) =
                unsafe { crate::stream::pyrowave_sdk::zero_copy::SdlVulkan::of_device(gpu) }
            {
                return !crate::stream::pyrowave_sdk::device_stalled(sdl.device)
                    && crate::native_decode::reclaim_deferred_vulkan_device(sdl.device);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = renderer;
    true
}

/// Destroys `renderer` and forgets the cached swapchain answers, so a renderer made later at the
/// same address asks its swapchain again.
///
/// Returns `true` when `renderer` was destroyed, or `false` when deferred Vulkan decode cleanup on
/// its shared GPU device could not confirm quiescence and `renderer` was intentionally preserved so
/// live Vulkan child handles are not orphaned under a destroyed `VkDevice`.
///
/// # Safety
/// `renderer` is live and not used after this when it returns `true`.
#[must_use]
pub unsafe fn destroy_renderer(renderer: *mut SDL_Renderer) -> bool {
    // Reclaim any deferred timed-out native Vulkan decode sessions attached to
    // this renderer's shared GPU device BEFORE SDL calls `vkDestroyDevice`
    // (Vulkan VUID-vkDestroyDevice-device-05137).
    // SAFETY: `renderer` is live per our caller contract.
    if !unsafe { reclaim_renderer_device(renderer) } {
        eprintln!(
            "nightjar sdl: deferred Vulkan decode cleanup on renderer device could not confirm \
             quiescence; preserving renderer/VkDevice to avoid destroying live child handles"
        );
        return false;
    }
    super::hdr::forget_swapchain_answers();
    // SAFETY: the caller's.
    unsafe { SDL_DestroyRenderer(renderer) };
    true
}

/// The last renderer's output decision on Linux (`make_renderer`); None on Windows.
static OUTPUT: std::sync::Mutex<Option<Result<crate::handheld::Output, crate::handheld::SdrReason>>> = std::sync::Mutex::new(None);

pub fn output_decision() -> Option<Result<crate::handheld::Output, crate::handheld::SdrReason>> {
    *OUTPUT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stands in for a renderer made with `decision`.
#[cfg(all(test, target_os = "linux"))]
pub(super) fn set_output_decision(decision: Option<Result<crate::handheld::Output, crate::handheld::SdrReason>>) {
    *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = decision;
}

/// A PQ renderer could not be made this run: its fallback stays, and no later renderer tries PQ
/// again (`handheld::pq_unused`).
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
static PQ_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg_attr(windows, allow(dead_code))]
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
pub fn pq_failed() -> bool {
    PQ_FAILED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The renderers made from here on are for an HDR stream's start (`handheld::choose`): only they
/// may present as HDR10 PQ.
static HDR_STREAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg_attr(windows, allow(dead_code))]
pub fn set_hdr_stream(hdr_stream: bool) {
    HDR_STREAM.store(hdr_stream, std::sync::atomic::Ordering::Relaxed);
}

/// Nightjar set the window's HDR state itself ([`set_window_hdr`]): a later renderer for the
/// window must not take it for the compositor's, and an SDR fallback puts it back.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
static WINDOW_HDR_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether Nightjar itself wrote `SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN` on the window.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn window_hdr_set_by_nightjar() -> bool {
    WINDOW_HDR_SET.load(std::sync::atomic::Ordering::Relaxed)
}

/// SDL wrote its own report over what Nightjar had set.
#[cfg(windows)]
pub(super) fn window_hdr_set_by_sdl() {
    WINDOW_HDR_SET.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Sets the window's HDR state SDL's renderer draws for: under gamescope SDL has none to read
/// (`handheld::gamescope_hdr_properties`), and an SDR fallback puts it back. On Windows for a
/// screen whose HDR SDL does not report (`super::hdr::follow_screen_hdr`).
///
/// # Safety
/// `window` is live.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
pub(super) unsafe fn set_window_hdr(window: *mut SDL_Window, hdr: Option<(f32, f32)>) {
    // SAFETY: caller guarantees `window` is live.
    unsafe { write_window_light(window, hdr.unwrap_or((1.0, 1.0))) };
    WINDOW_HDR_SET.store(hdr.is_some(), std::sync::atomic::Ordering::Relaxed);
}

/// Writes the window's SDR white and headroom as SDL does: a headroom above 1 is HDR.
///
/// # Safety
/// `window` is live.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
pub(super) unsafe fn write_window_light(window: *mut SDL_Window, (white, headroom): (f32, f32)) {
    // SAFETY: caller guarantees `window` is live.
    unsafe {
        let props = SDL_GetWindowProperties(window);
        SDL_SetFloatProperty(props, SDL_PROP_WINDOW_SDR_WHITE_LEVEL_FLOAT, white);
        SDL_SetFloatProperty(props, SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT, headroom);
        SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN, headroom > 1.0);
    }
}

/// Sets, before a renderer for `window` is made, the SDR white the patched SDL's renderer draws
/// its linear output with (`handheld::renderer_sdr_white`); None leaves it the window's own level.
/// SDL reads it when it makes the renderer and on each HDR report for the window.
///
/// # Safety
/// `window` is live.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
unsafe fn set_renderer_sdr_white(window: *mut SDL_Window, white: Option<f32>) {
    let name = crate::handheld::RENDERER_SDR_WHITE_PROPERTY.as_ptr();
    // SAFETY: caller guarantees `window` is live.
    unsafe {
        let props = SDL_GetWindowProperties(window);
        match white {
            Some(white) => SDL_SetFloatProperty(props, name, white),
            None => SDL_ClearProperty(props, name),
        };
    }
}

/// Linux's GPU renderer `renderer`, made from `props` with linear output: the HDR output for its
/// window (`handheld::plan`) or null for SDR. scRGB keeps it, on a desktop with [`crate::sdl::hdr_available`]
/// following the window's state once the compositor reports it (made again under gamescope, after
/// the window's HDR state is set); PQ (for an HDR stream's renderer, [`set_hdr_stream`], under
/// gamescope too unless `handheld::keeps_scrgb_first`) makes it
/// again with the PQ present, and once more as scRGB when that fails where scRGB is offered
/// (`handheld::fallback`), which then stays for the run ([`pq_failed`]). Logs the renderer, the
/// colour spaces offered and the decision, which [`output_decision`] keeps.
///
/// # Safety
/// `window` and `renderer` are live, `props` is the renderer's create properties.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
unsafe fn hdr_output(
    window: *mut SDL_Window,
    props: SDL_PropertiesID,
    renderer: *mut SDL_Renderer,
) -> *mut SDL_Renderer {
    use crate::handheld::{self, Output};
    // SAFETY: caller guarantees `window`, `renderer`, and `props` are live.
    unsafe {
        let gamescope = handheld::gamescope();
        let window_hdr = handheld::window_hdr_reported(
            SDL_GetBooleanProperty(SDL_GetWindowProperties(window), SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN, false),
            WINDOW_HDR_SET.load(std::sync::atomic::Ordering::Relaxed),
        );
        let offered = super::hdr::offered(renderer);
        let name = renderer_name(renderer);
        let display_hdr = super::hdr::display_hdr_for(window);
        let hdr_asked = super::hdr::hdr_asked();
        let hdr_stream = HDR_STREAM.load(std::sync::atomic::Ordering::Relaxed);
        // Gamescope defaults to scRGB (`NIGHTJAR_GAMESCOPE_PQ=1` opts into PQ) and plans as for no HDR stream.
        let scrgb_first = handheld::keeps_scrgb_first();
        // PQ that failed once this run is not tried again: its fallback serves HDR streams. Gamescope
        // offering HDR10 alone has no other, and tries it each time as before.
        let pq_failed_before = hdr_stream && !scrgb_first && offered.hdr10 && (!gamescope || offered.scrgb) && pq_failed();
        let prefer_pq = hdr_stream && !scrgb_first && !pq_failed_before;
        let plan = handheld::plan(gamescope, window_hdr, display_hdr, hdr_stream, prefer_pq, offered);
        // Straight to the display (KMS) only an HDR stream's renderer leaves SDR, as on video planes.
        #[cfg(target_os = "linux")]
        let plan = match crate::kms::active() {
            true => handheld::kms_hdr_stream_only(plan, hdr_stream),
            false => plan,
        };
        // Straight to the display (KMS) the Vulkan driver presents HDR itself, and Mesa up to a
        // release with the fix crashes once an HDR swapchain is replaced: off there unless asked
        // for (`handheld::kms_gpu_hdr`), and HDR streams play on video planes with OpenGL.
        #[cfg(target_os = "linux")]
        let plan = match crate::kms::active() && plan.decision.is_ok() {
            true => match handheld::kms_gpu_hdr(&gpu_driver_info(renderer), std::env::var_os(handheld::KMS_GPU_HDR_ENVIRONMENT).as_deref()) {
                Ok(()) => plan,
                Err(why) => {
                    eprintln!("nightjar: kms: no HDR on the GPU renderer: {why}");
                    handheld::Plan { decision: Err(handheld::SdrReason::KmsHdrOff), set_window_hdr: false, rebuild: false }
                }
            },
            false => plan,
        };
        // Straight to the display (KMS) SDL has no HDR state for the window either, as under
        // gamescope: Nightjar sets it for the HDR renderer, or SDL draws it as SDR.
        #[cfg(target_os = "linux")]
        let plan = handheld::Plan { set_window_hdr: plan.set_window_hdr || (crate::kms::active() && plan.decision.is_ok() && !window_hdr), ..plan };
        let mut decision = plan.decision;
        // The stream asked for HDR and PQ failed before: say that, not that PQ is for HDR streams only.
        if pq_failed_before && decision == Err(handheld::SdrReason::PqWithoutHdrStream) {
            decision = Err(handheld::SdrReason::PqFailed);
        }
        let mut renderer = renderer;
        let mut pq_error = None;
        let mut pq_failed = false;
        if let Ok(output) = decision {
            if plan.set_window_hdr {
                set_window_hdr(window, Some(handheld::gamescope_hdr_properties()));
            }
            // SDL reads the window's HDR state when it makes the renderer.
            if plan.rebuild {
                let _ = crate::sdl::destroy_renderer(renderer);
                set_renderer_sdr_white(window, handheld::renderer_sdr_white(gamescope, output == Output::Pq));
                if output == Output::Pq {
                    super::gpu_present::set_pq_present(props, true);
                    renderer = super::gpu_present::pq_renderer(window, props);
                } else {
                    renderer = SDL_CreateRendererWithProperties(props);
                }
                if output == Output::Pq {
                    super::gpu_present::set_pq_present(props, false);
                    if renderer.is_null() { pq_error = Some(super::error()); }
                }
            }
            decision = handheld::settle(output, !renderer.is_null(), !renderer.is_null() && super::hdr::swapchain_takes_hdr(renderer));
            if output == Output::Pq && decision.is_err() {
                PQ_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            // A desktop's PQ that could not be made: scRGB where it is offered, not SDR.
            if let (Err(_), Some(next)) = (decision, handheld::fallback(output, offered)) {
                if !renderer.is_null() { let _ = crate::sdl::destroy_renderer(renderer); }
                #[cfg(target_os = "linux")]
                super::gpu_present::forget_pass_through(window);
                set_renderer_sdr_white(window, handheld::renderer_sdr_white(gamescope, next == Output::Pq));
                renderer = SDL_CreateRendererWithProperties(props);
                pq_failed = true;
                decision = handheld::settle(next, !renderer.is_null(), !renderer.is_null() && super::hdr::swapchain_takes_hdr(renderer));
            }
        }
        if decision.is_err() {
            if !renderer.is_null() { let _ = crate::sdl::destroy_renderer(renderer); }
            #[cfg(target_os = "linux")]
            super::gpu_present::forget_pass_through(window);
            renderer = std::ptr::null_mut();
            if WINDOW_HDR_SET.load(std::sync::atomic::Ordering::Relaxed) { set_window_hdr(window, None); }
        }
        let line = handheld::describe(&name, gamescope, window_hdr, display_hdr, hdr_asked, hdr_stream, offered, decision, pq_failed || pq_failed_before);
        match pq_error {
            Some(why) => eprintln!("nightjar: {line} ({why})"),
            None => eprintln!("nightjar: {line}"),
        }
        *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(decision);
        renderer
    }
}

/// The tests' renderer: `create_renderer_with` without Vulkan video.
#[cfg(test)]
pub fn create_renderer(window: *mut SDL_Window, gpu: bool) -> *mut SDL_Renderer {
    create_renderer_with(window, gpu, false)
}

/// `create_renderer`, with the GPU renderer's device on Linux shared with PyroWave's GPU decoder
/// when its library is there, and with FFmpeg's Vulkan video when `vulkan_video` (a stream can
/// decode with it).
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub fn create_renderer_with(window: *mut SDL_Window, shaders: bool, _: bool) -> *mut SDL_Renderer {
    // The normal Metal renderer imports the decoder's IOSurface. Custom passes
    // use SDL's GPU renderer on Metal, which accepts our MSL fragment shaders.
    unsafe {
        let props = SDL_CreateProperties();
        SDL_SetPointerProperty(props, SDL_PROP_RENDERER_CREATE_WINDOW_POINTER, window.cast());
        SDL_SetStringProperty(props, SDL_PROP_RENDERER_CREATE_NAME_STRING,
            if shaders { c"gpu".as_ptr() } else { c"metal".as_ptr() });
        if shaders {
            SDL_SetStringProperty(props, SDL_PROP_GPU_DEVICE_CREATE_NAME_STRING, c"metal".as_ptr());
            SDL_SetBooleanProperty(props, SDL_PROP_RENDERER_CREATE_GPU_SHADERS_MSL_BOOLEAN, true);
        }
        let hdr = HDR_STREAM.load(std::sync::atomic::Ordering::Relaxed);
        // Apple TV: HDR goes out of the Metal renderer alone, on a TV that can show it; anything
        // else asks for SDR output.
        #[cfg(target_os = "tvos")]
        let hdr = super::tv_hdr::prepare(window, !shaders && hdr);
        if hdr {
            SDL_SetNumberProperty(props, SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER, SDL_COLORSPACE_SRGB_LINEAR.0.into());
        }
        // iPhone Duo: an HDR stream keeps its white at full brightness and only its highlights bend
        // (`vendor/sdl3-src/patches/metal-highlight-shoulder.patch`), and a picture drawn smaller, as
        // on the outer screen, or a little larger keeps its small text (`metal-sharp-downscale.patch`).
        #[cfg(target_os = "ios")]
        let shoulder = !shaders
            && crate::ios_bridge::is_foldable(crate::ios_bridge::uikit_window(window));
        #[cfg(target_os = "ios")]
        SDL_SetBooleanProperty(SDL_GetWindowProperties(window), HIGHLIGHT_SHOULDER.as_ptr(), shoulder);
        let mut renderer = SDL_CreateRendererWithProperties(props);
        if renderer.is_null() && !shaders {
            #[cfg(target_os = "tvos")]
            let _ = super::tv_hdr::prepare(window, false);
            eprintln!("nightjar: Metal renderer unavailable ({}); trying SDL's default SDR renderer", super::error());
            SDL_ClearProperty(props, SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER);
            SDL_ClearProperty(props, SDL_PROP_RENDERER_CREATE_NAME_STRING);
            renderer = SDL_CreateRendererWithProperties(props);
        }
        SDL_DestroyProperties(props);
        #[cfg(target_os = "ios")]
        if shoulder && !renderer.is_null() {
            let used = SDL_GetBooleanProperty(SDL_GetWindowProperties(window), HIGHLIGHT_SHOULDER_USED.as_ptr(), false);
            eprintln!("nightjar: Duo video shaders: {}", if used { "in use" } else { "SDL's own, the shaders did not compile" });
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if !renderer.is_null()
            && let Some(layer) = sdr_layer(renderer)
            && crate::mac_layer::leave_hdr(layer)
        {
            eprintln!("nightjar: the window's picture is back from HDR");
        }
        #[cfg(target_os = "macos")]
        if !renderer.is_null() {
            follow_display_colors(renderer);
        }
        renderer
    }
}

/// The patched SDL's window properties (`metal-highlight-shoulder.patch`): asked for before a
/// renderer is made, and whether that renderer has it.
#[cfg(any(target_os = "ios", test))]
const HIGHLIGHT_SHOULDER: &std::ffi::CStr = c"SDL.window.metal.highlight_shoulder";
#[cfg(any(target_os = "ios", test))]
const HIGHLIGHT_SHOULDER_USED: &std::ffi::CStr = c"SDL.window.metal.highlight_shoulder_used";

#[cfg(test)]
#[test]
fn the_highlight_patch_has_the_properties_asked_for_and_is_built_for_ios_only() {
    let patch = include_str!("../../../vendor/sdl3-src/patches/metal-highlight-shoulder.patch");
    for name in [HIGHLIGHT_SHOULDER, HIGHLIGHT_SHOULDER_USED] {
        assert!(patch.contains(&format!("\"{}\"", name.to_str().unwrap())));
    }
    assert!(include_str!("../../ios-deps.sh").contains("metal-highlight-shoulder.patch"));
    assert!(!include_str!("../../macos-deps.sh").contains("metal-highlight-shoulder.patch"));
    assert!(include_str!("../../ios-deps.sh").contains("metal-sharp-downscale.patch"));
    assert!(!include_str!("../../macos-deps.sh").contains("metal-sharp-downscale.patch"));
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub fn create_renderer_with(window: *mut SDL_Window, gpu: bool, vulkan_video: bool) -> *mut SDL_Renderer {
    // Linux (Unix, excluding macOS via fn cfg): PyroWave GPU SDK zero-copy shared library probe.
    #[cfg(unix)]
    let pyrowave = gpu && crate::stream::pyrowave_sdk::dll_path().is_some_and(|path| path.exists());
    // Windows (non-Unix): PyroWave SDK zero-copy path is Unix-only.
    #[cfg(not(unix))]
    let pyrowave = false;
    create_renderer_for(window, gpu, pyrowave, vulkan_video)
}

/// Whether the next GPU renderers' device shall have NVIDIA's optical flow, for frame generation:
/// only with the chip's own search chosen (`Method::tries`), so that without it the device is the one it
/// always was.
static OPTICAL_FLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn want_optical_flow(wanted: bool) {
    OPTICAL_FLOW.store(wanted, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the last renderer was asked to have it, or would not have got it.
// Unix (Linux, and macOS under tests): as the request in `create_renderer_for`.
#[cfg(any(target_os = "linux", all(unix, test)))]
static FLOW_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the renderer that is made now is to have it.
// Unix (Linux, and macOS under tests): as above.
#[cfg(any(target_os = "linux", all(unix, test)))]
fn asks_for_flow(gpu: bool) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let asks = gpu && OPTICAL_FLOW.load(Relaxed);
    FLOW_ASKED.store(asks, Relaxed);
    asks
}

/// Whether the GPU renderer has no optical flow only because it was made before that was wanted: made
/// anew it gets it. Asks Vulkan for its cards, once a renderer.
#[cfg(target_os = "linux")]
pub fn optical_flow_missing() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let missing =
        !FLOW_ASKED.load(Relaxed) && crate::stream::pyrowave_sdk::zero_copy::flow_devices();
    if !missing {
        FLOW_ASKED.store(true, Relaxed);
    }
    missing
}

/// The Vulkan requests a GPU renderer is tried with in turn, each with optical flow or without: none
/// where neither a decoder (`shared`) nor frame generation (`flow`) needs anything of its device.
#[cfg(any(target_os = "linux", test))]
fn requests(shared: bool, flow: bool) -> impl Iterator<Item = bool> {
    [flow.then_some(true), shared.then_some(false)]
        .into_iter()
        .flatten()
}

/// `create_renderer`, on Linux with `pyrowave` asking for the Vulkan features PyroWave's GPU decoder
/// needs and, apart from them, with `vulkan_video` the video extensions and decode queues FFmpeg's
/// Vulkan video needs, to decode on the renderer's own device (`zero_copy.rs`, `vulkan_video.rs`),
/// and, with either or without, for optical flow (`want_optical_flow`). When the devices lack what
/// is asked for, or the renderer cannot be made with it, it is made as without either, and the
/// reason is logged.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
pub fn create_renderer_for(
    window: *mut SDL_Window,
    gpu: bool,
    pyrowave: bool,
    vulkan_video: bool,
) -> *mut SDL_Renderer {
    *GPU_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // Unix (Linux, and macOS under tests): Vulkan zero-copy request for PyroWave and Vulkan video.
    #[cfg(unix)]
    for flow in requests(gpu && (pyrowave || vulkan_video), asks_for_flow(gpu)) {
        use crate::stream::pyrowave_sdk::zero_copy;
        match zero_copy::RendererRequest::new(pyrowave, vulkan_video, flow) {
            Ok(mut request) => {
                let video = request.video();
                // The request outlives the call, which copies what it needs of it.
                // PyroWave's compute queue only with the setting on (`queue::async_compute`).
                let compute_queue = request.pyrowave() && crate::stream::pyrowave_sdk::queue::async_compute();
                let renderer = make_renderer(window, gpu, request.options(), !video.usable().is_empty(), compute_queue, request.flow());
                // SAFETY: A live renderer made with the request.
                if !renderer.is_null() && unsafe { request.mark(renderer) } {
                    return renderer;
                }
                let why = if renderer.is_null() { super::error() } else { format!("it draws with {:?}", renderer_name(renderer)) };
                // SAFETY: Made above, unused.
                if !renderer.is_null() { let _ = unsafe { crate::sdl::destroy_renderer(renderer) }; }
                if request.flow() {
                    eprintln!("nightjar: frame generation: the GPU renderer cannot be made with NVIDIA optical flow ({why})");
                    continue;
                }
                let extensions: Vec<_> = video.names().iter().map(|name| name.to_string_lossy()).collect();
                zero_copy::note(&format!("the GPU renderer cannot be made with the Vulkan features {:?} and the video extensions {extensions:?} ({why}), so PyroWave GPU decoding will read its planes back and Vulkan video is not used", request.features().names()));
                break;
            }
            Err(why) => {
                if pyrowave || vulkan_video {
                    zero_copy::note_without_halves(&why);
                }
                break;
            }
        }
    }
    let _ = (pyrowave, vulkan_video);
    make_renderer(window, gpu, std::ptr::null_mut(), false, false, false)
}

/// Why the last GPU renderer asked for could not be made, when [`create_renderer_for`] made
/// another kind instead (or none).
static GPU_FAILURE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg_attr(windows, allow(dead_code))]
pub fn gpu_renderer_failure() -> Option<String> {
    GPU_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `window` must be live and `vulkan` null or valid for the call. With `vulkan`, a GPU renderer
/// that cannot be made is not replaced by another kind; `decode_queues` asks the patched SDL for
/// its extra video decode queues (`vulkan_video::DECODE_QUEUES_PROPERTY`), `compute_queue` for
/// one more queue for PyroWave's decodes (`zero_copy::COMPUTE_QUEUE_PROPERTY`), `optical_flow` for
/// frame generation's (`zero_copy::OPTICAL_FLOW_PROPERTY`).
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test
))]
fn make_renderer(
    window: *mut SDL_Window,
    gpu: bool,
    vulkan: *mut SDL_GPUVulkanOptions,
    decode_queues: bool,
    compute_queue: bool,
    optical_flow: bool,
) -> *mut SDL_Renderer {
    // SAFETY: The window is live, `vulkan` null or valid, and all property strings are static.
    unsafe {
        #[cfg(target_os = "linux")]
        super::gpu_present::prepare_window_scanout(window, gpu);
        let props = SDL_CreateProperties();
        if !vulkan.is_null() {
            SDL_SetPointerProperty(props, SDL_PROP_GPU_DEVICE_CREATE_VULKAN_OPTIONS_POINTER, vulkan.cast());
        }
        // Unix (Linux, and macOS under tests): patched SDL property for Vulkan video decode queues.
        #[cfg(unix)]
        if decode_queues {
            SDL_SetBooleanProperty(props, crate::vulkan_video::DECODE_QUEUES_PROPERTY.as_ptr(), true);
        }
        // Unix (Linux, and macOS under tests): patched SDL property for PyroWave async compute queue.
        #[cfg(unix)]
        if compute_queue {
            SDL_SetBooleanProperty(props, crate::stream::pyrowave_sdk::zero_copy::COMPUTE_QUEUE_PROPERTY.as_ptr(), true);
        }
        // Unix (Linux, and macOS under tests): patched SDL property for the optical flow queue.
        #[cfg(unix)]
        if optical_flow {
            SDL_SetBooleanProperty(props, crate::stream::pyrowave_sdk::zero_copy::OPTICAL_FLOW_PROPERTY.as_ptr(), true);
        }
        // Windows (non-Unix): extra Vulkan decode/compute queue properties are Unix-only.
        #[cfg(not(unix))]
        let _ = (decode_queues, compute_queue, optical_flow);
        SDL_SetPointerProperty(
            props,
            SDL_PROP_RENDERER_CREATE_WINDOW_POINTER,
            window.cast(),
        );
        if !cfg!(windows) && gpu {
            SDL_SetStringProperty(props, SDL_PROP_RENDERER_CREATE_NAME_STRING, c"gpu".as_ptr());
            SDL_SetBooleanProperty(
                props,
                SDL_PROP_RENDERER_CREATE_GPU_SHADERS_SPIRV_BOOLEAN,
                true,
            );
        }
        let ask_linear = if cfg!(windows) {
            gpu
        } else {
            gpu && HDR_STREAM.load(std::sync::atomic::Ordering::Relaxed)
        };
        SDL_SetNumberProperty(
            props,
            SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER,
            i64::from(if ask_linear {
                SDL_COLORSPACE_SRGB_LINEAR.0
            } else {
                SDL_COLORSPACE_SRGB.0
            }),
        );
        // Linux's GPU renderer starts as scRGB only for HDR streams; the launcher and SDR streams
        // stay on an SDR swapchain (`nightjar#216`) without creating a transient HDR swapchain.
        if !cfg!(windows) && gpu {
            if ask_linear {
                set_renderer_sdr_white(window, crate::handheld::renderer_sdr_white(crate::handheld::gamescope(), false));
            } else {
                set_renderer_sdr_white(window, None);
                if WINDOW_HDR_SET.load(std::sync::atomic::Ordering::Relaxed) {
                    set_window_hdr(window, None);
                }
            }
        }
        let mut renderer = SDL_CreateRendererWithProperties(props);
        if !cfg!(windows) && gpu && !renderer.is_null() {
            if ask_linear {
                renderer = hdr_output(window, props, renderer);
            } else {
                #[cfg(target_os = "linux")]
                super::gpu_present::forget_pass_through(window);
                #[cfg(target_os = "linux")]
                let reason = if crate::kms::active() {
                    crate::handheld::SdrReason::KmsWithoutHdrStream
                } else {
                    crate::handheld::SdrReason::SdrStream
                };
                #[cfg(not(target_os = "linux"))]
                let reason = crate::handheld::SdrReason::SdrStream;
                *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(reason));
            }
        }
        if renderer.is_null() {
            SDL_SetNumberProperty(
                props,
                SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER,
                i64::from(SDL_COLORSPACE_SRGB.0),
            );
            renderer = SDL_CreateRendererWithProperties(props);
        }
        if renderer.is_null() && !cfg!(windows) && gpu && vulkan.is_null() {
            let why = super::error();
            SDL_ClearProperty(props, SDL_PROP_RENDERER_CREATE_NAME_STRING);
            renderer = SDL_CreateRendererWithProperties(props);
            if !renderer.is_null() {
                eprintln!("nightjar: the GPU renderer could not be made ({why}), so Nightjar draws with {:?}: no HDR, PyroWave GPU decoding or shader passes", renderer_name(renderer));
            }
            *GPU_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
        }
        // Linux without the GPU renderer: no `hdr_output` decision, so an HDR stream's refusal
        // names the renderer instead of the compositor.
        if !cfg!(windows) && !renderer.is_null() && renderer_name(renderer) != "gpu" {
            *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(crate::handheld::SdrReason::NoGpuRenderer));
        }
        if !renderer.is_null() {
            super::latency::apply_d3d11_latency(renderer);
        }
        SDL_DestroyProperties(props);
        renderer
    }
}

#[cfg(test)]
mod driver_tests {
    #[test]
    fn optical_flow_is_requested_with_the_decoders_needs_or_alone() {
        let asked = |shared, flow| super::requests(shared, flow).collect::<Vec<_>>();
        assert_eq!(
            asked(false, true),
            [true],
            "software decoding, without PyroWave's library"
        );
        assert_eq!(
            asked(true, true),
            [true, false],
            "without it where the renderer cannot be made so"
        );
        assert_eq!(asked(true, false), [false]);
        assert!(asked(false, false).is_empty());
    }

    /// The crash guard's file keeps one line: a driver's multi-line text matches itself next time.
    #[test]
    fn a_drivers_text_goes_on_one_line() {
        let parts = ["gpu".to_owned(), "AMD Radeon 780M (RADV PHOENIX)".to_owned(), String::new(), "Driver Build: 85da404\nDate: 11/30/20\n".to_owned()];
        assert_eq!(super::one_line(&parts), "gpu AMD Radeon 780M (RADV PHOENIX) Driver Build: 85da404 Date: 11/30/20");
    }
}
