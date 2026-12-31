//! Unit tests for SDL helpers, HDR metadata, display luminance, and swapchain answer caching.

use super::*;

/// SDL answers every file dialog on iOS with "not supported": none may be asked for there.
#[test]
fn every_file_dialog_has_its_ios_counterpart() {
    let source = include_str!("../sdl.rs");
    let mut dialogs = 0;
    for function in source.split("\npub fn ").skip(1) {
        let body = function.split("\n}").next().unwrap_or(function);
        if !body.contains("SDL_ShowOpen") && !body.contains("SDL_ShowSave") {
            continue;
        }
        dialogs += 1;
        let name = body.split('(').next().unwrap_or(body);
        assert!(body.contains("cfg!(target_os = \"ios\")"), "{name}");
    }
    assert_eq!(dialogs, 8);
}

#[test]
fn an_ios_save_goes_into_the_apps_folder_or_says_that_there_is_none() {
    let folder = PathBuf::from("Documents");
    assert_eq!(
        in_folder(Some(folder.clone()), Some("nightjar-shortcuts.json")),
        Ok(Some(folder.join("nightjar-shortcuts.json")))
    );
    assert_eq!(in_folder(Some(folder.clone()), None), Ok(Some(folder)));
    assert!(in_folder(None, None).is_err());
}

/// No dialog asks before an iPhone's export replaces the last one.
#[test]
fn an_ios_export_leaves_the_files_before_it_alone() {
    let folder = std::env::temp_dir().join(format!("nightjar-exports-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["shortcuts.json", "shortcuts (2).json", "shortcuts (3).json"] {
        let path = in_folder(Some(folder.clone()), Some("shortcuts.json")).unwrap();
        assert_eq!(path, Some(folder.join(name)));
        std::fs::write(folder.join(name), b"kept").unwrap();
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_wheel_turn_keeps_sdls_values_on_every_platform() {
    // SAFETY: an all-zero SDL_MouseWheelEvent is a valid value.
    let mut w: SDL_MouseWheelEvent = unsafe { std::mem::zeroed() };
    (w.x, w.y) = (1.5, -2.0);
    assert_eq!(wheel_turn(&w), (1.5, -2.0), "an unflipped turn stays as it is");
    w.direction = SDL_MOUSEWHEEL_FLIPPED;
    assert_eq!(wheel_turn(&w), (1.5, -2.0),
        "macOS and Wayland already adjusted the values to the system setting, the flag only reports it");
}

#[test]
fn a_mouse_wheel_turned_under_shift_on_macos_stays_vertical() {
    assert_eq!(
        wheel_turn_under_shift((-1.0, 0.0)),
        (0.0, 1.0),
        "a notch up, which macOS turned sideways"
    );
    assert_eq!(
        wheel_turn_under_shift((3.0, 0.0)),
        (0.0, -3.0),
        "three notches down"
    );
    assert_eq!(
        wheel_turn_under_shift((0.4, 0.0)),
        (0.4, 0.0),
        "a trackpad's sideways swipe stays sideways"
    );
    assert_eq!(
        wheel_turn_under_shift((0.0, 2.0)),
        (0.0, 2.0),
        "a vertical turn macOS left alone"
    );
    assert_eq!(
        wheel_turn_under_shift((1.0, 1.0)),
        (1.0, 1.0),
        "a diagonal turn is no Shift shortcut"
    );
}

#[test]
fn trackpad_vertical_swipe_drops_sideways_drift_without_blocking_horizontal_or_diagonal() {
    use std::time::{Duration, Instant};

    let t0 = Instant::now();
    let mut lock = ScrollAxisLock::default();

    // A vertical Mac trackpad swipe with small sideways drift and stray horizontal tail ticks.
    assert_eq!(lock.filter((0.03, -0.20), t0), (0.0, -0.20));
    assert_eq!(
        lock.filter((-0.04, -0.25), t0 + Duration::from_millis(8)),
        (0.0, -0.25)
    );
    assert_eq!(
        lock.filter((0.02, 0.0), t0 + Duration::from_millis(16)),
        (0.0, 0.0),
        "isolated horizontal drift inside a vertical swipe is dropped"
    );
    assert_eq!(
        lock.filter((0.05, -0.18), t0 + Duration::from_millis(24)),
        (0.0, -0.18)
    );

    // After a pause >= 150 ms, a horizontal swipe locks onto horizontal and drops vertical drift.
    let t1 = t0 + Duration::from_millis(200);
    assert_eq!(lock.filter((0.25, 0.04), t1), (0.25, 0.0));
    assert_eq!(
        lock.filter((0.18, -0.03), t1 + Duration::from_millis(8)),
        (0.18, 0.0)
    );
    assert_eq!(
        lock.filter((0.0, 0.02), t1 + Duration::from_millis(16)),
        (0.0, 0.0)
    );

    // A deliberate 45-degree diagonal pan after a pause passes both axes freely.
    let t2 = t1 + Duration::from_millis(200);
    assert_eq!(lock.filter((0.20, -0.20), t2), (0.20, -0.20));
    assert_eq!(
        lock.filter((0.15, -0.02), t2 + Duration::from_millis(8)),
        (0.15, -0.02)
    );

    // Sustained sideways movement mid-vertical-swipe (>= 0.5 notches) unlocks cleanly.
    let t3 = t2 + Duration::from_millis(200);
    assert_eq!(lock.filter((0.0, -0.25), t3), (0.0, -0.25));
    assert_eq!(
        lock.filter((0.25, 0.0), t3 + Duration::from_millis(8)),
        (0.0, 0.0)
    );
    assert_eq!(
        lock.filter((0.30, 0.0), t3 + Duration::from_millis(16)),
        (0.30, 0.0),
        "deliberate sideways turn breaks vertical lock"
    );

    // Discrete physical mouse wheel notches never lock out an immediate tilt click.
    let t4 = t3 + Duration::from_millis(200);
    assert_eq!(lock.filter((0.0, -1.0), t4), (0.0, -1.0));
    assert_eq!(
        lock.filter((1.0, 0.0), t4 + Duration::from_millis(20)),
        (1.0, 0.0)
    );
}

#[test]
fn the_hdr10_swapchain_gets_the_hosts_metadata_capped_at_the_output_peak() {
    // BT.2020 primaries and D65 in 1/50000 units, a 1000-nit mastering display at 0.005 nits.
    let host = nightjar_core::control::HdrMetadata {
        display_primaries: [(35400, 14600), (8500, 39850), (6550, 2300)],
        white_point: (15635, 16450),
        max_display_luminance: 1000,
        min_display_luminance: 50,
        max_content_light_level: 1200,
        max_frame_average_light_level: 400,
        max_full_frame_luminance: 0,
    };
    let metadata = swapchain_hdr_metadata(&host, Some(600.0)).unwrap();
    assert_eq!(metadata.primaries, [[0.708, 0.292], [0.17, 0.797], [0.131, 0.046]]);
    assert_eq!(metadata.white_point, [0.3127, 0.329]);
    assert_eq!((metadata.max_luminance, metadata.max_content_light_level, metadata.max_frame_average_light_level), (600.0, 600.0, 400.0),
        "SDL tone maps to the window's 600 nits first: the compositor must not map again");
    assert_eq!(metadata.min_luminance, 0.005);
    let uncapped = swapchain_hdr_metadata(&host, None).unwrap();
    assert_eq!((uncapped.max_luminance, uncapped.max_content_light_level), (1000.0, 1200.0), "no window peak yet: as sent");
    let unknown_cll = nightjar_core::control::HdrMetadata { max_content_light_level: 0, max_frame_average_light_level: 0, ..host };
    let unknown_cll = swapchain_hdr_metadata(&unknown_cll, Some(600.0)).unwrap();
    assert_eq!((unknown_cll.max_content_light_level, unknown_cll.max_frame_average_light_level), (0.0, 0.0), "unknown light levels stay unknown");
    // The content's peak a description that follows the desktop declares: MaxCLL, else the
    // mastering peak, both capped as the swapchain has them.
    assert_eq!(content_peak(Some(&metadata)), Some(600.0));
    assert_eq!(content_peak(Some(&uncapped)), Some(1200.0));
    assert_eq!(content_peak(Some(&unknown_cll)), Some(600.0));
    assert_eq!(content_peak(None), None);
    // KWin and wlroots end a client whose mastering minimum is not below its maximum.
    assert_eq!(swapchain_hdr_metadata(&nightjar_core::control::HdrMetadata::default(), Some(600.0)), None, "zeroed metadata is none");
    let inverted = nightjar_core::control::HdrMetadata { max_display_luminance: 1, min_display_luminance: 10_000, ..host };
    assert_eq!(swapchain_hdr_metadata(&inverted, None), None, "1 nit over 1 nit");
    assert_eq!(swapchain_hdr_metadata(&host, Some(0.004)), None, "a peak capped below the minimum");
    // VkHdrMetadataEXT: sType, pNext, then 12 floats.
    assert_eq!(std::mem::size_of::<SwapchainHdrMetadata>(), 16 + 12 * 4);
    assert_eq!(metadata.s_type, 1_000_105_000);
}

fn hint(name: *const c_char) -> String {
    // SAFETY: a NUL-terminated name; SDL returns its own string or null.
    let value = unsafe { SDL_GetHint(name) };
    if value.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(value) }.to_string_lossy().into_owned()
}

// nightjar#80: SDL's internals, reached through the static SDL of a Linux build, as a Wayland
// output's late description reaches them. The dummy driver opens no device or window.
#[cfg(target_os = "linux")]
#[test]
fn a_display_hdr_state_that_arrives_after_the_display_is_seen() {
    unsafe extern "C" {
        fn SDL_GetVideoDisplay(display: SDL_DisplayID) -> *mut std::ffi::c_void;
        fn SDL_SetDisplayHDRProperties(display: *mut std::ffi::c_void, hdr: *const [f32; 2]);
    }
    let _sdl = TEST_LOCK.lock().unwrap();
    // SAFETY: on one thread under the lock; the display is live until the subsystem quits, and
    // [SDR white, headroom] is SDL_HDROutputProperties.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr());
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        let display = SDL_GetVideoDisplay(SDL_GetPrimaryDisplay());
        assert!(!display.is_null(), "{}", error());
        assert!(!any_display_hdr(), "added without HDR");
        SDL_SetDisplayHDRProperties(display, &[2.5, 4.0]);
        assert!(any_display_hdr(), "the compositor's answer turned it on");
        SDL_SetDisplayHDRProperties(display, &[1.0, 1.0]);
        assert!(!any_display_hdr(), "and off again");
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
    }
}

// What Windows' choice of scRGB rests on (win_renderer.rs), in SDL itself: a window is created with
// its display's HDR, and its flag follows when HDR is switched while it is open.
#[cfg(target_os = "linux")]
#[test]
fn a_window_has_the_hdr_of_its_display_from_its_creation_on() {
    unsafe extern "C" {
        fn SDL_GetVideoDisplay(display: SDL_DisplayID) -> *mut std::ffi::c_void;
        fn SDL_SetDisplayHDRProperties(display: *mut std::ffi::c_void, hdr: *const [f32; 2]);
    }
    let state = |hdr: bool| if hdr { [2.5_f32, 4.0] } else { [1.0, 1.0] };
    let _sdl = TEST_LOCK.lock().unwrap();
    // SAFETY: as in the test above; each window is destroyed before the next one.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr());
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        let id = SDL_GetPrimaryDisplay();
        let display = SDL_GetVideoDisplay(id);
        assert!(!display.is_null(), "{}", error());
        for hdr in [false, true] {
            SDL_SetDisplayHDRProperties(display, &state(hdr));
            let window = SDL_CreateWindow(c"HDR switch".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
            assert!(!window.is_null(), "{}", error());
            assert_eq!(compositor_window_hdr(window), hdr, "as created");
            SDL_SetDisplayHDRProperties(display, &state(!hdr));
            // Stock SDL, as on Windows, leaves the display's property as it was.
            SDL_SetBooleanProperty(SDL_GetDisplayProperties(id), SDL_PROP_DISPLAY_HDR_ENABLED_BOOLEAN, hdr);
            assert_eq!(compositor_window_hdr(window), !hdr, "switched while it is open");
            assert_eq!(window_display_hdr(window), hdr, "the display's property would be out of date");
            SDL_DestroyWindow(window);
        }
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
    }
}

// iPhone Duo: the headroom written on the window never reached the renderer, which draws by its own.
#[cfg(target_os = "linux")]
#[test]
fn the_renderer_reads_the_hdr_written_on_its_window() {
    const MARK: i32 = 0x4844;
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: on one thread under the lock; the window and its renderer go before SDL does.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr());
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        let window = SDL_CreateWindow(c"HDR written".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        let renderer = SDL_CreateRenderer(window, c"software".as_ptr());
        assert!(!renderer.is_null(), "{}", error());
        let props = SDL_GetRendererProperties(renderer);
        // SDL writes this one over whenever it reads the window again; its SDR output has 1.
        SDL_SetFloatProperty(props, SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 9.0);
        renderer::write_window_light(window, (1.0, 4.0));
        let mut event: SDL_Event = std::mem::zeroed();
        event.window.r#type = SDL_EVENT_WINDOW_HDR_STATE_CHANGED;
        event.window.windowID = SDL_GetWindowID(window);
        SDL_PushEvent(&mut event);
        assert_eq!(SDL_GetFloatProperty(props, SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 0.0), 9.0, "a pushed event is lost on it");
        SDL_FlushEvent(SDL_EVENT_WINDOW_HDR_STATE_CHANGED.0);
        window_hdr_written(window, MARK);
        assert_eq!(SDL_GetFloatProperty(props, SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 0.0), 1.0, "read again");
        let kind = SDL_EVENT_WINDOW_HDR_STATE_CHANGED.0;
        assert_eq!(SDL_PeepEvents(&mut event, 1, SDL_GETEVENT, kind, kind), 1, "and the event loop hears of it");
        assert_eq!((event.window.data1, event.window.data2), (1, MARK));
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
    }
}

// nightjar#534: Windows switches a screen's HDR, and SDL is silent where its last report for the
// window already said the same. Holds on a screen in HDR and on one in SDR.
#[cfg(windows)]
#[test]
fn a_window_that_follows_its_screen_reads_it_again_with_each_change_and_ends_as_sdl_had_it() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a hidden window made, used and destroyed on this thread.
    unsafe {
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        let window = SDL_CreateWindow(c"HDR follow".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        assert!(!window.is_null(), "{}", error());
        crate::stream::Streaming::watch_moves(window);
        let made = window_light(window);
        let stale = Some((3.0, 7.0));
        renderer::set_window_hdr(window, stale);
        reread_displays(window);
        assert_eq!(window_light(window), (3.0, 7.0), "no HDR stream: nothing is read or written");
        follow_screen_hdr(window);
        let followed = window_light(window);
        assert_ne!(followed, (3.0, 7.0), "the screen's own");
        renderer::set_window_hdr(window, stale);
        reread_displays(window);
        assert_eq!(window_light(window), followed, "read again, and cleared where the screen is in SDR");
        renderer::set_window_hdr(window, stale);
        hdr::LAST_MONITOR.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(SDL_SetWindowPosition(window, 40, 50) && SDL_SyncWindow(window), "{}", error());
        assert_eq!(window_light(window), followed, "read again on another monitor");
        unfollow_screen_hdr(window);
        assert_eq!(window_light(window), made);
        assert!(!renderer::window_hdr_set_by_nightjar(), "nothing of Nightjar's stays");
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
    }
}

// The renderer read the light of a screen in HDR, then HDR went off (or the screen's SDR white is
// another), and SDL is silent: the menu stayed as bright as before until the stream ended.
#[cfg(windows)]
#[test]
fn sdl_draws_at_the_white_the_window_has_now() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a hidden window and its renderer made, used and destroyed on this thread.
    unsafe {
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        let window = SDL_CreateWindow(c"HDR white".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        assert!(!window.is_null(), "{}", error());
        crate::stream::Streaming::watch_moves(window);
        renderer::set_window_hdr(window, Some((7.5, 5.0)));
        let renderer = create_renderer_with(window, true, false);
        assert!(!renderer.is_null() && renderer_linear(renderer), "{}", error());
        let white = || {
            assert!(SDL_SetRenderDrawColor(renderer, 255, 255, 255, 255) && SDL_RenderClear(renderer));
            middle(renderer)
        };
        assert!((white() - 7.5).abs() < 0.01 && sdl_has_the_headroom(renderer), "as SDL read it: {}", white());
        follow_screen_hdr(window);
        let (now, headroom) = window_light(window);
        assert_ne!(now, 7.5, "the screen's own");
        assert!((white() - now).abs() < 0.01, "{} for {now}", white());
        assert!((drawn_white(renderer) - now).abs() < 0.01);
        assert!(!sdl_has_the_headroom(renderer));
        assert_eq!(hdr_available(renderer), headroom > 1.0);
        unfollow_screen_hdr(window);
        assert!((white() - window_light(window).0).abs() < 0.01, "after the stream");
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
    }
}

/// What `draw` answers on a renderer that read a white of 600 nits and whose window is on a screen of
/// 200 now, and on one made there.
#[cfg(windows)]
pub(crate) fn on_a_darker_screen<T>(mut draw: impl FnMut(*mut SDL_Renderer) -> T) -> (T, T) {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shown = |made: (f32, f32)| {
        // SAFETY: a hidden window and its renderer made, used and destroyed on this thread.
        unsafe {
            assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
            SDL_SetHint(SDL_HINT_RENDER_DIRECT3D_THREADSAFE, c"1".as_ptr());
            let window = SDL_CreateWindow(c"Darker screen".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
            renderer::write_window_light(window, made);
            let renderer = create_renderer_with(window, true, false);
            assert!(!renderer.is_null() && renderer_linear(renderer), "{}", error());
            renderer::write_window_light(window, (2.5, 4.0));
            SDL_SetFloatProperty(SDL_GetRendererProperties(renderer), SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 4.0);
            draw_at_window_white(window);
            let mut before = 0.0;
            SDL_GetRenderColorScale(renderer, &mut before);
            let answer = draw(renderer);
            let mut after = 0.0;
            SDL_GetRenderColorScale(renderer, &mut after);
            assert_eq!((before, after), (2.5 / made.0, before), "the scale is back");
            SDL_DestroyRenderer(renderer);
            SDL_DestroyWindow(window);
            SDL_QuitSubSystem(SDL_INIT_VIDEO);
            answer
        }
    };
    (shown((7.5, 5.0)), shown((2.5, 4.0)))
}

/// A grey 64x64 picture as a decoder gives it, which SDL has to convert before a pass can read it.
#[cfg(windows)]
pub(crate) fn grey_yuv(renderer: *mut SDL_Renderer) -> *mut SDL_Texture {
    let (y, uv) = ([126_u8; 64 * 64], [128_u8; 32 * 32]);
    // SAFETY: a live renderer; the planes are read before this returns.
    unsafe {
        let picture = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_IYUV, SDL_TEXTUREACCESS_STATIC, 64, 64);
        assert!(SDL_UpdateYUVTexture(picture, std::ptr::null(), y.as_ptr(), 64, uv.as_ptr(), 32, uv.as_ptr(), 32), "{}", error());
        picture
    }
}

/// The red in the middle of the back buffer as it stands there, in units of 80 nits.
#[cfg(windows)]
pub(crate) fn middle(renderer: *mut SDL_Renderer) -> f32 {
    // SAFETY: a live renderer; the surfaces are freed here.
    unsafe {
        let read = SDL_RenderReadPixels(renderer, std::ptr::null());
        SDL_SetFloatProperty(SDL_GetSurfaceProperties(read), SDL_PROP_SURFACE_SDR_WHITE_POINT_FLOAT, 1.0);
        SDL_SetStringProperty(SDL_GetSurfaceProperties(read), SDL_PROP_SURFACE_TONEMAP_OPERATOR_STRING, c"none".as_ptr());
        let floats = SDL_ConvertSurface(read, SDL_PIXELFORMAT_RGBA128_FLOAT);
        assert!(!floats.is_null(), "{}", error());
        let row = (*floats).pixels.cast::<u8>().add((*floats).h as usize / 2 * (*floats).pitch as usize);
        let red = *row.cast::<f32>().add((*floats).w as usize / 2 * 4);
        SDL_DestroySurface(read);
        SDL_DestroySurface(floats);
        red
    }
}

// SDL marks what it reads back with the white it read itself, so a screenshot came out too dark.
#[cfg(windows)]
#[test]
fn a_screenshot_is_as_bright_as_the_screen_the_window_is_on_now() {
    let (moved, made) = on_a_darker_screen(|renderer| {
        // SAFETY: a live renderer.
        unsafe { assert!(SDL_SetRenderDrawColor(renderer, 128, 128, 128, 255) && SDL_RenderClear(renderer)) };
        capture_frame_rgba(renderer).unwrap().2[0]
    });
    assert!(made > 90, "{made}");
    assert!(moved.abs_diff(made) <= 1, "{moved} for {made}");
}

// nightjar#132: SDL kept the screen awake from the first window until Nightjar quit.
#[test]
fn the_screen_is_kept_awake_only_while_streaming() {
    let _sdl = TEST_LOCK.lock().unwrap();
    screen_sleeps_outside_streams();
    // SAFETY: on one thread under the lock; the dummy driver opens no device or window.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr());
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        assert!(SDL_ScreenSaverEnabled(), "the launcher lets the screen sleep");
        keep_screen_awake(true);
        assert!(!SDL_ScreenSaverEnabled(), "a stream keeps it awake");
        keep_screen_awake(false);
        assert!(SDL_ScreenSaverEnabled(), "and lets it go when it ends");
        // In the launcher, controller input holds it for a while: the desktop does not see it.
        let mut launcher = LauncherAwake::default();
        let now = std::time::Instant::now();
        launcher.apply(now, false);
        assert!(SDL_ScreenSaverEnabled(), "no controller input yet");
        launcher.apply(now, true);
        assert!(!SDL_ScreenSaverEnabled(), "a transfer needs it");
        launcher.apply(now, false);
        assert!(SDL_ScreenSaverEnabled(), "and is done");
        launcher.active(now);
        launcher.apply(now, false);
        assert!(!SDL_ScreenSaverEnabled(), "a controller was used");
        launcher.apply(now + LAUNCHER_AWAKE - std::time::Duration::from_secs(1), false);
        assert!(!SDL_ScreenSaverEnabled());
        launcher.apply(now + LAUNCHER_AWAKE, false);
        assert!(SDL_ScreenSaverEnabled(), "free to sleep once it has been idle");
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
        SDL_ResetHint(SDL_HINT_VIDEO_ALLOW_SCREENSAVER);
        SDL_ResetHint(SDL_HINT_SCREENSAVER_INHIBIT_ACTIVITY_NAME);
    }
}

#[test]
fn clipboard_is_rejected_on_clipboardless_video_drivers() {
    assert!(!driver_has_system_clipboard(None));
    assert!(!driver_has_system_clipboard(Some("")));
    assert!(!driver_has_system_clipboard(Some("kmsdrm")));
    assert!(!driver_has_system_clipboard(Some("offscreen")));
    assert!(!driver_has_system_clipboard(Some("dummy")));
    assert!(driver_has_system_clipboard(Some("windows")));
    assert!(driver_has_system_clipboard(Some("cocoa")));
    assert!(driver_has_system_clipboard(Some("wayland")));
    assert!(driver_has_system_clipboard(Some("x11")));

    let _sdl = TEST_LOCK.lock().unwrap();
    // SAFETY: on one thread under the lock; the dummy driver opens no device or window.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr());
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", error());
        // SDL3's in-process fallback clipboard returns true for SDL_SetClipboardText on dummy,
        // but copy_text must still report false so callers fall back to saving a file.
        assert!(!copy_text("latency results"), "dummy driver has no system clipboard");
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
    }
}

#[test]
fn alt_f4_reaches_the_game_only_while_streaming() {
    let _sdl = TEST_LOCK.lock().unwrap();
    alt_f4_to_host(true);
    assert_eq!(hint(SDL_HINT_WINDOWS_CLOSE_ON_ALT_F4), "0");
    alt_f4_to_host(false);
    assert_eq!(hint(SDL_HINT_WINDOWS_CLOSE_ON_ALT_F4), "1");
}

#[test]
fn the_title_bar_takes_dark_mode_first_and_the_page_colours_as_colorrefs() {
    let night = [0x14, 0x16, 0x1F];
    let text = [0xE3, 0xE4, 0xEE];
    let attributes = title_bar_attributes(night, text);
    // Dark mode first: Windows 10 refuses the colours but still takes it.
    assert_eq!(attributes[0], (20, 1));
    assert_eq!(attributes[1..], [(34, 0x001F_1614), (35, 0x001F_1614), (36, 0x00EE_E4E3)]);
    // Windows 10 1809 to 1909 know dark mode as 19; the colours have no older number.
    assert_eq!(title_bar_fallback(20), Some(19));
    assert!(attributes[1..].iter().all(|(attribute, _)| title_bar_fallback(*attribute).is_none()));
    assert_eq!(title_bar_needs(20), "Windows 10 1809 or later");
    assert_eq!(title_bar_needs(35), "Windows 11");
}

mod luminance_tests {
    use super::super::hdr::{luminance_of, reported_display_caps};
    use rubylight_protocol::control::DisplayCaps;
    use rubylight_protocol::hdr_calibration::HdrCalibrationVolume;

    #[test]
    fn the_launch_gets_the_values_the_control_message_carries() {
        let caps = DisplayCaps { hdr: true, max_centinits: 100_000, max_average_centinits: 40_000, min_decimillinits: 50 };
        let luminance = luminance_of(&caps).unwrap();
        assert_eq!(luminance.query_parameters(), "&minBrightness=0.005&maxBrightness=1000.0&maxAverageBrightness=400.0");
        // No output description: nothing is sent and the host picks its own.
        assert_eq!(luminance_of(&DisplayCaps::default()), None);
    }

    /// Straight to the display (KMS) the OpenGL renderer never has HDR, but the video planes do:
    /// the host was told SDR, and the calibration from nightjar#313 was dropped at each start.
    #[test]
    fn an_hdr_stream_on_video_planes_reports_hdr_and_its_calibration() {
        let sdr = DisplayCaps::default();
        let volume = HdrCalibrationVolume { min_millinits: 5, peak_nits: 1800, max_fall_nits: 650 };
        assert_eq!(reported_display_caps(sdr, true, true, Some(volume)), volume.to_display_caps());
        assert_eq!(reported_display_caps(sdr, true, true, None), DisplayCaps { hdr: true, ..sdr });
        // Without the planes the renderer's answer stands, and an SDR stream claims nothing.
        assert_eq!(reported_display_caps(sdr, true, false, Some(volume)), sdr);
        assert_eq!(reported_display_caps(sdr, false, true, Some(volume)), sdr);
        let hdr = DisplayCaps { hdr: true, max_centinits: 100_000, ..sdr };
        assert_eq!(reported_display_caps(hdr, true, false, Some(volume)), volume.to_display_caps());
        assert_eq!(reported_display_caps(hdr, false, false, Some(volume)), hdr);
    }
}

mod swapchain_answer_tests {
    use super::super::hdr::SWAPCHAIN_ANSWERS_KEPT;
    use super::*;

    fn state(width: i32) -> SwapchainState {
        SwapchainState { device: 0x1000, display: 1, display_hdr: true, window_hdr: true, width, height: 1080 }
    }

    #[test]
    fn an_answer_is_kept_for_the_state_it_was_asked_in() {
        let mut answers = SwapchainAnswers::new();
        let generation = answers.generation();
        assert_eq!(answers.get(7, state(1920)), None);
        answers.store(generation, 7, state(1920), true);
        assert_eq!(answers.get(7, state(1920)), Some(true));
        // A resize, a display change or a renderer of another device asks SDL again.
        assert_eq!(answers.get(7, state(2560)), None);
        assert_eq!(answers.get(8, state(1920)), None);
        let other_display = SwapchainState { display: 2, ..state(1920) };
        assert_eq!(answers.get(7, other_display), None);
        let other_device = SwapchainState { device: 0x2000, ..state(1920) };
        assert_eq!(answers.get(7, other_device), None);
    }

    #[test]
    fn a_new_answer_for_a_renderer_replaces_its_old_one() {
        let mut answers = SwapchainAnswers::new();
        let generation = answers.generation();
        answers.store(generation, 7, state(1920), true);
        answers.store(generation, 7, state(2560), false);
        assert_eq!(answers.get(7, state(1920)), None);
        assert_eq!(answers.get(7, state(2560)), Some(false));
        assert_eq!(answers.entries.len(), 1);
    }

    #[test]
    fn forgetting_drops_every_answer_and_a_stale_one_is_not_stored() {
        let mut answers = SwapchainAnswers::new();
        let before = answers.generation();
        answers.store(before, 7, state(1920), true);
        answers.store(before, 8, state(1920), false);
        answers.forget_all();
        assert_eq!(answers.get(7, state(1920)), None);
        assert_eq!(answers.get(8, state(1920)), None);
        // An answer computed before the forget (while SDL was still asked) is dropped, not kept.
        answers.store(before, 7, state(1920), true);
        assert_eq!(answers.get(7, state(1920)), None);
        // One computed after it is kept.
        let after = answers.generation();
        assert_ne!(before, after);
        answers.store(after, 7, state(1920), false);
        assert_eq!(answers.get(7, state(1920)), Some(false));
    }

    #[test]
    fn the_oldest_renderer_goes_when_too_many_are_kept() {
        let mut answers = SwapchainAnswers::new();
        let generation = answers.generation();
        for renderer in 0..=SWAPCHAIN_ANSWERS_KEPT {
            answers.store(generation, renderer, state(1920), true);
        }
        assert_eq!(answers.entries.len(), SWAPCHAIN_ANSWERS_KEPT);
        assert_eq!(answers.get(0, state(1920)), None);
        assert_eq!(answers.get(SWAPCHAIN_ANSWERS_KEPT, state(1920)), Some(true));
    }
}

#[test]
fn display_hdr_capable_unifies_sdl_window_kms_and_gamescope_signals() {
    // Plain SDR desktop: false.
    assert!(!resolve_display_hdr_capable(false, false, false, false, None));
    // Standard display HDR (Windows, macOS, Wayland color-management): true.
    assert!(resolve_display_hdr_capable(true, false, false, false, None));
    // Wayland frog color-management (only window HDR enabled): true.
    assert!(resolve_display_hdr_capable(false, true, false, false, None));
    // Linux tty / KMS HDR TV (`nightjar#276`): SDL reports no display HDR, KMS connector+EDID says HDR -> true.
    assert!(resolve_display_hdr_capable(false, false, true, false, None));
    // Linux tty / KMS SDR monitor: false.
    assert!(!resolve_display_hdr_capable(false, false, false, false, None));
    // Gamescope with GPU renderer: trusts WSI offer (OLED/HDR TV = true, LCD/SDR = false).
    assert!(resolve_display_hdr_capable(false, false, false, true, Some(true)));
    assert!(!resolve_display_hdr_capable(false, false, false, true, Some(false)));
    // Gamescope before GPU renderer (OpenGL): defaults to true so HDR Auto can upgrade to GPU.
    assert!(resolve_display_hdr_capable(false, false, false, true, None));
}

#[test]
fn screenshot_retention_keeps_the_newest_and_trims_oldest_first() {
    use std::path::PathBuf;
    let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    let shot = |n: u64, bytes: u64| {
        (
            PathBuf::from(format!("nightjar-{n}.png")),
            base + std::time::Duration::from_secs(n),
            bytes,
        )
    };
    // Over the count cap: the 5 oldest go, the newest 30 stay.
    let shots: Vec<_> = (0..35).map(|n| shot(n, 1)).collect();
    let trim = screenshots_to_trim(shots);
    assert_eq!(trim.len(), 5);
    assert!(trim.contains(&PathBuf::from("nightjar-0.png")));
    assert!(trim.contains(&PathBuf::from("nightjar-4.png")));
    assert!(!trim.contains(&PathBuf::from("nightjar-5.png")));
    assert!(!trim.contains(&PathBuf::from("nightjar-34.png")));
    // Over the size cap but under the count: older ones go until the rest fit, and the
    // newest stays however large it is on its own.
    let mib = 1 << 20;
    let shots = vec![shot(3, 600 * mib), shot(2, 10 * mib), shot(1, 10 * mib), shot(0, 10 * mib)];
    let trim = screenshots_to_trim(shots);
    assert_eq!(
        trim,
        vec![
            PathBuf::from("nightjar-2.png"),
            PathBuf::from("nightjar-1.png"),
            PathBuf::from("nightjar-0.png")
        ]
    );
    // Nothing to trim stays nothing.
    assert!(screenshots_to_trim(vec![shot(1, 1), shot(0, 1)]).is_empty());
    assert!(screenshots_to_trim(Vec::new()).is_empty());
}

#[test]
fn screenshot_retention_preserves_other_images_and_named_demo_exports() {
    use std::fs;
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis();
    let dir = std::env::temp_dir().join(format!("nightjar-capture-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let unrelated = [
        "picture.png", "art.PNG", "nightjar-launcher-draft.png", "nightjar-cover-1780000000000.png",
        "nightjar-stream-123.png", "nightjar-launcher-1780000000000 (1).png",
        "nightjar-stream-1780000000000.png.backup.png", "nightjar-stream-1780000000000.jpg",
    ];
    for file in unrelated {
        fs::write(dir.join(file), b"keep").unwrap();
    }
    let existing: Vec<_> = (0..=MAX_SCREENSHOTS)
        .map(|n| {
            let kind = if n % 2 == 0 { "stream" } else { "launcher" };
            let path = dir.join(format!("nightjar-{kind}-{}.png", 1_780_000_000_000u64 + n as u64));
            fs::write(&path, b"old capture").unwrap();
            path
        })
        .collect();
    let pixel = || CapturedScreenshot { width: 1, height: 1, pixels: vec![1, 2, 3, 255] };
    let demo = dir.join("home.png");
    encode_screenshot(pixel(), &demo).unwrap();
    assert!(existing.iter().all(|path| path.exists()));
    let current = dir.join("nightjar-stream-1790000000000.png");
    encode_screenshot(pixel(), &current).unwrap();
    assert!(demo.exists() && current.exists());
    assert_eq!(existing.iter().filter(|path| path.exists()).count(), MAX_SCREENSHOTS - 1);
    for file in unrelated {
        assert_eq!(fs::read(dir.join(file)).unwrap(), b"keep");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn spawn_screenshot_encode_fires_waker_after_pushing_result() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    };
    use std::time::{Duration, Instant};

    let tmp_dir = std::env::temp_dir().join(format!("nightjar-shot-waker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let out_path = tmp_dir.join("test.png");

    let _ = take_screenshot_results();
    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let saw_result_before_waker = Arc::new(AtomicBool::new(false));
    let done_clone = Arc::clone(&done);
    let saw_clone = Arc::clone(&saw_result_before_waker);

    let captured = CapturedScreenshot {
        pixels: vec![0xFF, 0x00, 0x80, 0xFF],
        width: 1,
        height: 1,
    };
    spawn_screenshot_encode(captured, out_path.clone(), move || {
        // Waker runs strictly after `push_screenshot_result`, so results are visible immediately.
        let results = take_screenshot_results();
        saw_clone.store(results.len() == 1 && results[0].is_ok(), Ordering::Release);
        let (lock, cv) = &*done_clone;
        *lock.lock().unwrap() = true;
        cv.notify_one();
    })
    .unwrap();

    let (lock, cv) = &*done;
    let guard = lock.lock().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut g = guard;
    while !*g {
        let wait = deadline.saturating_duration_since(Instant::now());
        assert!(!wait.is_zero(), "screenshot waker timed out");
        let (next, _) = cv.wait_timeout(g, wait).unwrap();
        g = next;
    }
    assert!(saw_result_before_waker.load(Ordering::Acquire));
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn exclusive_fullscreen_mode_selection_matches_physical_pixels_for_hidpi() {
    let mode = |w, h, pixel_density, refresh_rate| FullscreenModeCandidate {
        w,
        h,
        pixel_density,
        refresh_rate,
    };

    // HiDPI-only 2240x1260@2x (4480x2520 backing) covers a 2560x1440 stream
    // even though logical points 2240x1260 < 2560x1440.
    let hidpi_only = [
        mode(1920, 1080, 1.0, 240.0),
        mode(2240, 1260, 2.0, 240.0),
    ];
    assert_eq!(
        pick_exclusive_fullscreen_mode(&hidpi_only, 2560, 1440, 240.0, Some(2.0)),
        Some(1)
    );

    // Exact backing-pixel match at Retina 2x (1280x720@2x = 2560x1440) beats oversized modes
    // and preserves preferred desktop density when tied with 2560x1440@1x.
    let mixed = [
        mode(2560, 1440, 1.0, 120.0),
        mode(2560, 1440, 1.0, 240.0),
        mode(1280, 720, 2.0, 240.0),
        mode(2240, 1260, 2.0, 240.0),
    ];
    assert_eq!(
        pick_exclusive_fullscreen_mode(&mixed, 2560, 1440, 240.0, Some(2.0)),
        Some(2)
    );
    assert_eq!(
        pick_exclusive_fullscreen_mode(&mixed, 2560, 1440, 240.0, Some(1.0)),
        Some(1)
    );
    // Refresh rate matching picks 120 Hz over 240 Hz when 120 Hz is requested.
    assert_eq!(
        pick_exclusive_fullscreen_mode(&mixed, 2560, 1440, 120.0, Some(1.0)),
        Some(0)
    );

    // No mode covers the requested pixels: returns None so caller falls back to borderless.
    let smaller = [mode(1920, 1080, 1.0, 120.0)];
    assert_eq!(
        pick_exclusive_fullscreen_mode(&smaller, 2560, 1440, 120.0, None),
        None
    );
}

#[test]
fn macos_skips_display_mode_switches_on_scaled_or_matching_modes_and_checks_bounds() {
    let mode = |w, h, pixel_density, refresh_rate| FullscreenModeCandidate {
        w,
        h,
        pixel_density,
        refresh_rate,
    };
    let scaled_current = Some((2240, 1260, 2.0));
    // Scaled macOS displays (Retina / BetterDisplay HiDPI) never run CGDisplaySetDisplayMode.
    assert!(!compatible_fullscreen_geometry(true, scaled_current, (2240, 1260, 2.0)));
    assert!(!compatible_fullscreen_geometry(true, scaled_current, (1280, 720, 2.0)));
    assert!(!compatible_fullscreen_geometry(true, scaled_current, (2560, 1440, 1.0)));
    assert!(!compatible_fullscreen_geometry(true, None, (2240, 1260, 2.0)));
    // Non-macOS keeps all modes eligible; unscaled 1x macOS displays can switch among 1x modes.
    assert!(compatible_fullscreen_geometry(false, scaled_current, (2560, 1440, 1.0)));
    assert!(compatible_fullscreen_geometry(false, scaled_current, (2240, 1260, 2.0)));
    assert!(compatible_fullscreen_geometry(true, Some((1920, 1080, 1.0)), (2560, 1440, 1.0)));
    assert!(!compatible_fullscreen_geometry(true, Some((1920, 1080, 1.0)), (1920, 1080, 2.0)));

    // macOS skips CGDisplaySetDisplayMode when the chosen mode already matches the active desktop
    // mode (exact or within 0.5 Hz, e.g. 239.96 vs 240.0 / 59.94 vs 60.0), and skips scaled modes
    // even when refresh differs (e.g. 120 fps on 240 Hz HiDPI).
    let unscaled_240 = mode(2560, 1440, 1.0, 240.0);
    let at_240 = (2560, 1440, 240.0);
    assert!(!needs_display_mode_switch(true, Some(unscaled_240), unscaled_240, at_240));
    assert!(!needs_display_mode_switch(
        true,
        Some(mode(2560, 1440, 1.0, 239.96)),
        unscaled_240,
        at_240
    ));
    assert!(!needs_display_mode_switch(
        true,
        Some(mode(2560, 1440, 1.0, 0.0)),
        mode(2560, 1440, 1.0, 0.0),
        at_240
    ));
    assert!(!needs_display_mode_switch(
        true,
        Some(mode(2240, 1260, 2.0, 240.0)),
        mode(2240, 1260, 2.0, 120.0),
        (2560, 1440, 120.0)
    ));
    // A mode that shows all of the stream stays: no switch down to its refresh or its size, which
    // would set the display's link up again for nothing (nightjar#355).
    assert!(!needs_display_mode_switch(
        true,
        Some(unscaled_240),
        mode(2560, 1440, 1.0, 120.0),
        (2560, 1440, 120.0)
    ));
    assert!(!needs_display_mode_switch(
        true,
        Some(unscaled_240),
        mode(1920, 1080, 1.0, 240.0),
        (1920, 1080, 240.0)
    ));
    assert!(!needs_display_mode_switch(
        true,
        Some(mode(3840, 2160, 1.0, 120.0)),
        mode(2560, 1440, 1.0, 60.0),
        (2560, 1440, 60.0)
    ));
    for (desktop_hz, stream_hz) in [(120.0, 60.0), (119.88, 60.0), (360.0, 60.0), (240.0, 30.0)] {
        assert!(
            !needs_display_mode_switch(
                true,
                Some(mode(2560, 1440, 1.0, desktop_hz)),
                mode(2560, 1440, 1.0, stream_hz),
                (2560, 1440, stream_hz)
            ),
            "{desktop_hz} Hz shows {stream_hz} fps evenly"
        );
    }
    // A refresh that is no whole multiple of the stream's rate shows it unevenly, so the display
    // switches to a mode that is one, and only to such a mode.
    for (desktop_hz, stream_hz) in [
        (144.0, 120.0),
        (144.0, 60.0),
        (75.0, 60.0),
        (100.0, 60.0),
        (165.0, 120.0),
    ] {
        let desktop = Some(mode(2560, 1440, 1.0, desktop_hz));
        assert!(
            needs_display_mode_switch(
                true,
                desktop,
                mode(2560, 1440, 1.0, stream_hz),
                (2560, 1440, stream_hz)
            ),
            "{desktop_hz} Hz shows {stream_hz} fps unevenly"
        );
        assert!(!needs_display_mode_switch(
            true,
            desktop,
            mode(2560, 1440, 1.0, desktop_hz),
            (2560, 1440, stream_hz)
        ));
    }
    // A display that does not tell its refresh is left alone.
    assert!(!needs_display_mode_switch(
        true,
        Some(mode(2560, 1440, 1.0, 0.0)),
        mode(2560, 1440, 1.0, 60.0),
        (2560, 1440, 60.0)
    ));
    // Unscaled 1x macOS display still switches for more of the stream's pixels or its refresh.
    assert!(needs_display_mode_switch(
        true,
        Some(mode(2560, 1440, 1.0, 60.0)),
        unscaled_240,
        at_240
    ));
    assert!(needs_display_mode_switch(
        true,
        Some(mode(1920, 1080, 1.0, 240.0)),
        unscaled_240,
        at_240
    ));
    assert!(needs_display_mode_switch(true, None, unscaled_240, at_240));
    // Non-macOS (e.g. Windows exclusive fullscreen) always applies the chosen mode.
    assert!(needs_display_mode_switch(false, Some(unscaled_240), unscaled_240, at_240));
    assert!(needs_display_mode_switch(
        false,
        Some(mode(2240, 1260, 2.0, 240.0)),
        mode(2240, 1260, 2.0, 240.0),
        at_240
    ));

    // Exact match, secondary-monitor origin, and 1-point fractional-scale rounding pass.
    assert!(fullscreen_covers_display((0, 0), (2240, 1260), (0, 0, 2240, 1260)));
    assert!(fullscreen_covers_display((2560, 0), (2240, 1260), (2560, 0, 2240, 1260)));
    assert!(fullscreen_covers_display((1, -1), (2239, 1261), (0, 0, 2240, 1260)));

    // Vertical offset from stale mainDisplayHeight (e.g. 2240x1260 -> 2560x1440) fails.
    assert!(!fullscreen_covers_display((0, -180), (2560, 1440), (0, 0, 2560, 1440)));
    // Shrunk 1280x720 window left on a 2240x1260 HiDPI desktop fails.
    assert!(!fullscreen_covers_display((0, 220), (1280, 720), (0, 0, 2240, 1260)));
    // Degenerate bounds fail safely.
    assert!(!fullscreen_covers_display((0, 0), (0, 0), (0, 0, 2240, 1260)));
    assert!(!fullscreen_covers_display((0, 0), (2240, 1260), (0, 0, 0, 0)));
}

/// What SDL lists on a Wayland desktop for a 3840x2160 screen at `scale` (read with SDL 3.4.22 under
/// KWin 6.8): the screen's pixels, the scaled desktop's points with their density, and the sizes it
/// can have the compositor enlarge. The desktop's own mode comes first here.
fn wayland_modes(scale: f32) -> (FullscreenModeCandidate, Vec<FullscreenModeCandidate>) {
    let mode = |w, h, pixel_density| FullscreenModeCandidate { w, h, pixel_density, refresh_rate: 120.0 };
    let desktop = match scale {
        2.0 => mode(1920, 1080, 2.0),
        1.75 => mode(2194, 1234, 3840.0 / 2194.0),
        1.5 => mode(2560, 1440, 1.5),
        _ => mode(3840, 2160, 1.0),
    };
    let mut modes = vec![mode(3840, 2160, 1.0)];
    if scale != 1.0 {
        modes.push(desktop);
    }
    modes.extend([(3200, 1800), (2880, 1620), (2560, 1600), (2560, 1440), (1920, 1080), (1280, 720)].map(|(w, h)| mode(w, h, 1.0)));
    (desktop, modes)
}

/// The surface a stream gets: SDL makes a fullscreen window with a mode exactly its `w` x `h`
/// pixels, and one without a mode the whole screen.
fn wayland_surface(scale: f32, stream: (i32, i32)) -> ((i32, i32), bool) {
    let (desktop, modes) = wayland_modes(scale);
    let picked = exclusive_mode(FullscreenModes::Surface, Some(desktop), &modes, (stream.0, stream.1, 120.0));
    (picked.map_or(desktop.backing_pixels(), |i| (modes[i].w, modes[i].h)), picked.is_none())
}

#[test]
fn a_scaled_wayland_desktop_shows_a_fullscreen_stream_in_all_its_pixels() {
    // At 200 % the stream got 1920x1080 pixels, at 175 % 2194x1234 and at 150 % 2560x1440.
    for scale in [2.0, 1.75, 1.5] {
        let (surface, borderless) = wayland_surface(scale, (3840, 2160));
        assert_eq!(surface, (3840, 2160), "scale {scale}");
        // Borderless keeps the desktop's density: menus and pointer keep their size.
        assert!(borderless, "scale {scale}");
        // An ultrawide stream takes the screen's width too.
        assert_eq!(wayland_surface(scale, (3440, 1440)).0, (3840, 2160), "scale {scale}");
        // Larger than the screen: borderless, as before.
        assert_eq!(wayland_surface(scale, (5120, 2880)), ((3840, 2160), true), "scale {scale}");
    }
    // Unscaled, the mode was always the screen's.
    assert_eq!(wayland_surface(1.0, (3840, 2160)), ((3840, 2160), false));
}

#[test]
fn a_smaller_wayland_stream_keeps_a_surface_of_its_own_size() {
    for scale in [2.0, 1.75, 1.5, 1.0] {
        for stream in [(2560, 1440), (1920, 1080), (1280, 720)] {
            assert_eq!(wayland_surface(scale, stream), (stream, false), "scale {scale}");
        }
    }
    // A screen SDL has no list for (2880x1800 at 200 %) has all its pixels as well.
    let mode = |w, h, pixel_density| FullscreenModeCandidate { w, h, pixel_density, refresh_rate: 120.0 };
    let desktop = mode(1440, 900, 2.0);
    let modes = [mode(2880, 1800, 1.0), desktop, mode(2560, 1600, 1.0), mode(1920, 1200, 1.0)];
    let picked = |w, h| exclusive_mode(FullscreenModes::Surface, Some(desktop), &modes, (w, h, 120.0));
    assert_eq!(picked(2880, 1800), None);
    assert_eq!(picked(1920, 1200), Some(3));
}

#[test]
fn displays_that_switch_keep_their_choice_of_modes() {
    let mode = |w, h, pixel_density| FullscreenModeCandidate { w, h, pixel_density, refresh_rate: 120.0 };
    // Windows and X11: pixels at density 1 whatever the scaling, and always the chosen mode.
    let modes = [mode(1920, 1080, 1.0), mode(3840, 2160, 1.0)];
    let picked = exclusive_mode(FullscreenModes::Switch, Some(modes[1]), &modes, (3840, 2160, 120.0));
    assert_eq!(picked, Some(1));
    // A Mac stays on a scaled desktop, and on one that shows all of the stream.
    let scaled = mode(1920, 1080, 2.0);
    assert_eq!(exclusive_mode(FullscreenModes::MacSwitch, Some(scaled), &modes, (3840, 2160, 120.0)), None);
    assert_eq!(exclusive_mode(FullscreenModes::MacSwitch, Some(modes[1]), &modes, (3840, 2160, 120.0)), None);
    assert_eq!(exclusive_mode(FullscreenModes::MacSwitch, Some(modes[0]), &modes, (3840, 2160, 120.0)), Some(1));
}

fn audio_category_hint() -> Option<String> {
    // SAFETY: SDL returns a static/NUL-terminated string or null; copied before returning.
    let value = unsafe { SDL_GetHint(SDL_HINT_AUDIO_CATEGORY) };
    (!value.is_null()).then(|| {
        unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned()
    })
}

#[test]
fn the_interface_category_is_ambient_only_while_that_device_opens() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: serialized under `TEST_LOCK`; both strings are static and NUL-terminated.
    unsafe { SDL_SetHint(SDL_HINT_AUDIO_CATEGORY, c"ambient".as_ptr()) };
    let media_seen = with_default_audio_category(audio_category_hint);
    assert_eq!(
        media_seen, None,
        "stream, microphone and Work opens start from SDL's default category"
    );
    assert_eq!(audio_category_hint(), None);
    let interface_seen = with_interface_audio_category(audio_category_hint);
    assert_eq!(interface_seen.as_deref(), Some("ambient"));
    assert_eq!(audio_category_hint(), None);
    // SAFETY: serialized under `TEST_LOCK`.
    unsafe { SDL_ResetHint(SDL_HINT_AUDIO_CATEGORY) };
}

#[test]
fn audio_category_wrappers_serialize_concurrent_opens() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (media_tx, media_rx) = std::sync::mpsc::channel();

    let interface_thread = std::thread::spawn(move || {
        with_interface_audio_category(|| {
            assert_eq!(audio_category_hint().as_deref(), Some("ambient"));
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            // No concurrent default-category open may have cleared the hint mid-open.
            assert_eq!(audio_category_hint().as_deref(), Some("ambient"));
        });
    });

    entered_rx.recv().unwrap();

    let media_thread = std::thread::spawn(move || {
        with_default_audio_category(|| {
            let hint = audio_category_hint();
            media_tx.send(hint).unwrap();
        });
    });

    assert!(
        media_rx
            .recv_timeout(std::time::Duration::from_millis(30))
            .is_err(),
        "default-category open must wait while interface-category open holds the lock"
    );

    release_tx.send(()).unwrap();
    interface_thread.join().unwrap();
    let media_hint = media_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("default-category open must proceed once interface open finishes");
    media_thread.join().unwrap();
    assert_eq!(media_hint, None);
    assert_eq!(audio_category_hint(), None);

    // Parallel interleaving across threads must never cross-contaminate hints.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..200 {
                let seen = with_interface_audio_category(audio_category_hint);
                assert_eq!(seen.as_deref(), Some("ambient"));
            }
        });
        scope.spawn(|| {
            for _ in 0..200 {
                let seen = with_default_audio_category(audio_category_hint);
                assert_eq!(seen, None);
            }
        });
    });
    assert_eq!(audio_category_hint(), None);
}

#[test]
fn external_audio_session_keeps_external_hint_across_default_and_interface_opens() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct ResetExternal;
    impl Drop for ResetExternal {
        fn drop(&mut self) {
            set_external_audio_session(false);
        }
    }
    let _reset = ResetExternal;

    set_external_audio_session(true);
    assert_eq!(audio_category_hint().as_deref(), Some("external"));

    // Stream playback, microphone, and controller opens must keep "external" while `ios_bridge`
    // owns AVAudioSession so SDL CoreAudio never overwrites category/mode/AllowBluetooth.
    let stream_seen = with_default_audio_category(audio_category_hint);
    assert_eq!(stream_seen.as_deref(), Some("external"));
    assert_eq!(audio_category_hint().as_deref(), Some("external"));

    // Even if an interface open ran defensively, dropping its guard restores "external".
    let interface_seen = with_interface_audio_category(audio_category_hint);
    assert_eq!(interface_seen.as_deref(), Some("ambient"));
    assert_eq!(audio_category_hint().as_deref(), Some("external"));

    // Once the stream session deactivates, non-interface opens return to SDL's default category.
    set_external_audio_session(false);
    assert_eq!(audio_category_hint(), None);
    let work_seen = with_default_audio_category(audio_category_hint);
    assert_eq!(work_seen, None);
    assert_eq!(audio_category_hint(), None);
}

#[test]
fn ios_audio_session_close_patch_is_wired_for_ios_and_tvos_only() {
    let patch = include_str!("../../../vendor/sdl3-src/patches/ios-audio-session-close.patch");
    assert!(patch.contains("a/src/audio/coreaudio/SDL_coreaudio.m"));
    assert!(patch.contains("data.closing = open ? NULL : device;"));
    assert!(patch.contains("device != data->closing"));
    assert!(patch.contains("SDL_strcasecmp(hint, \"external\") == 0"));
    assert!(patch.contains("open || session_active"));
    assert!(patch.contains("AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation"));
    assert!(include_str!("../../ios-deps.sh").contains("ios-audio-session-close.patch"));
    assert!(!include_str!("../../macos-deps.sh").contains("ios-audio-session-close.patch"));
}

#[cfg(target_os = "macos")]
#[test]
fn a_trackpad_scrolls_a_mac_host_as_far_as_the_fingers_go() {
    let start = std::time::Instant::now();
    let at = |ms| start + std::time::Duration::from_millis(ms);
    // Thirty points for a notch there, ten here: a third of a notch for the same way.
    let mut lock = ScrollAxisLock::for_host(30);
    let (_, y) = lock.filter((0.0, -0.3), at(0));
    assert!((y + 0.1).abs() < 1e-6, "{y}");
    // A whole ten points inside the swipe are a trackpad's too.
    let (_, y) = lock.filter((0.0, -1.0), at(8));
    assert!((y + 1.0 / 3.0).abs() < 1e-6, "{y}");
    // A mouse wheel's notch stays one, and so does everything for a PC that says nothing.
    assert_eq!(lock.filter((0.0, -1.0), at(400)), (0.0, -1.0));
    let mut plain = ScrollAxisLock::for_host(-1);
    assert_eq!(plain.filter((0.0, -0.3), at(0)), (0.0, -0.3));
}
