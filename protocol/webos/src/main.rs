//! Nightjar for LG webOS TVs: a native app (installed in Developer Mode as an .ipk) that finds,
//! pairs with and streams from PCs running Sunshine or another Moonlight host, on the shared
//! `nightjar-core` engine. The TV's SDL2 gives the window and input, NDL DirectMedia decodes.

// The TV runs Linux. Elsewhere (a workspace build on macOS or Windows) the crate is an empty
// program: the TV's libraries and the Linux calls it makes are not there.
#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod decoder_limit;
#[cfg(target_os = "linux")]
mod doctor;
#[cfg(target_os = "linux")]
mod dualsense;
#[cfg(target_os = "linux")]
mod extras;
// What only Nightjar Root does; its tests run with the ordinary app's too.
#[cfg(all(target_os = "linux", any(feature = "root", test)))]
#[cfg_attr(not(feature = "root"), allow(dead_code))]
mod game_mode;
#[cfg(target_os = "linux")]
mod gfx;
#[cfg(target_os = "linux")]
mod guests;
// Pure HEVC Main10 PQ encoder runs its tests on every system.
#[cfg(any(target_os = "linux", test))]
mod hdr_calibration;
// As `game_mode`.
#[cfg(all(target_os = "linux", any(feature = "root", test)))]
#[cfg_attr(not(feature = "root"), allow(dead_code))]
mod homebrew;
#[cfg(target_os = "linux")]
mod hosts;
#[cfg(target_os = "linux")]
mod input;
#[cfg(target_os = "linux")]
mod keyboard;
// Knows nothing of the TV, so its tests run on every system.
#[cfg(any(target_os = "linux", test))]
mod load_watch;
#[cfg(target_os = "linux")]
mod locale;
#[cfg(target_os = "linux")]
mod log;
#[cfg(target_os = "linux")]
mod media;
#[cfg(target_os = "linux")]
mod ndl;
#[cfg(target_os = "linux")]
mod net_test;
#[cfg(target_os = "linux")]
mod network;
#[cfg(target_os = "linux")]
mod opus;
#[cfg(target_os = "linux")]
mod pad_grab;
#[cfg(target_os = "linux")]
mod pads;
#[cfg(target_os = "linux")]
mod pages;
#[cfg(target_os = "linux")]
mod pairing;
#[cfg(target_os = "linux")]
mod paths;
// Pure PhaseTracker and closed-loop tests run on every OS; Wayland FFI is Linux-only.
#[cfg(any(target_os = "linux", test))]
mod phase;
#[cfg(target_os = "linux")]
mod power;
#[cfg(target_os = "linux")]
mod quit;
// As `game_mode`.
#[cfg(all(target_os = "linux", any(feature = "root", test)))]
#[cfg_attr(not(feature = "root"), allow(dead_code))]
mod root_tune;
#[cfg(target_os = "linux")]
mod rooted;
#[cfg(target_os = "linux")]
mod sdl;
#[cfg(target_os = "linux")]
mod settings;
#[cfg(target_os = "linux")]
mod stream;
#[cfg(target_os = "linux")]
mod telemetry;
// As above.
#[cfg(any(target_os = "linux", test))]
mod ten_bit;
// As above.
#[cfg(any(target_os = "linux", test))]
mod text_follow;
#[cfg(target_os = "linux")]
mod trouble;
#[cfg(target_os = "linux")]
mod usb_mouse;
// As above.
#[cfg(any(target_os = "linux", test))]
mod vdec_guard;

/// The app id in `appinfo.json`; webOS also passes it to the process as `APPID`.
#[cfg(all(target_os = "linux", not(feature = "root")))]
pub const APP_ID: &str = "com.butterpollo.nightjar";
#[cfg(all(target_os = "linux", feature = "root"))]
pub const APP_ID: &str = "com.butterpollo.nightjar.root";

/// The app's name on the TV, in `appinfo.json` as well, and the TV's name on a PC and in a private
/// network.
#[cfg(all(target_os = "linux", not(feature = "root")))]
pub const APP_NAME: &str = "Nightjar";
#[cfg(all(target_os = "linux", not(feature = "root")))]
pub const DEVICE_NAME: &str = "LG TV (Nightjar)";
#[cfg(all(target_os = "linux", feature = "root"))]
pub const APP_NAME: &str = "Nightjar Root";
#[cfg(all(target_os = "linux", feature = "root"))]
pub const DEVICE_NAME: &str = "LG TV (Nightjar Root)";

#[cfg(target_os = "linux")]
fn main() {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--check-private-networks"))
    {
        if let Err(provider) = nightjar_core::internet::networks::check_libraries() {
            eprintln!("nightjar: could not load {provider}");
            std::process::exit(1);
        }
        return;
    }
    std::process::exit(run());
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn local_day(secs: u64) -> i64 {
    if let Ok(t) = libc::time_t::try_from(secs) {
        // SAFETY: zeroed `libc::tm` written by thread-safe POSIX `localtime_r`.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let out = unsafe { libc::localtime_r(&t, &mut tm) };
        if !out.is_null() {
            return nightjar_desktop_ui::platform_hooks::days_from_civil(
                i64::from(tm.tm_year) + 1900,
                (tm.tm_mon + 1).max(1) as u32,
                tm.tm_mday.max(1) as u32,
            );
        }
    }
    (secs / 86_400) as i64
}

#[cfg(target_os = "linux")]
fn register_platform_hooks() {
    nightjar_desktop_config::register_internet_hook(app::internet_play);
    nightjar_desktop_ui::platform_hooks::register(platform_hooks());
}

#[cfg(target_os = "linux")]
fn platform_hooks() -> nightjar_desktop_ui::platform_hooks::PlatformHooks {
    nightjar_desktop_ui::platform_hooks::PlatformHooks {
        pyrowave_probe: |_, _, _| {
            let why = nightjar_desktop_config::strings::tr("PyroWave isn’t available on a TV");
            Some(Err(why.to_owned()))
        },
        local_day,
        copy_text: |_| false,
        font_loader: Some((gfx::webos_system_fonts, gfx::is_usable_outline_face)),
        // Homebrew Channel updates the app, from the repository added on the TV.
        self_update_checks: || false,
        conn_test_start: net_test::start,
        hdr_calibration_supported: hdr_calibration::supported,
        tv_root: rooted::access,
        ..nightjar_desktop_ui::platform_hooks::PlatformHooks::default()
    }
}

#[cfg(target_os = "linux")]
fn run() -> i32 {
    register_platform_hooks();
    logf!(
        "{APP_NAME} {} for webOS starting, data in {}{}",
        nightjar_desktop_config::VERSION,
        paths::data_dir().display(),
        if paths::data_dir_persistent() {
            ""
        } else {
            " (lost when the TV restarts)"
        }
    );
    log::keep_panics();
    for refused in paths::data_dir_refused() {
        logf!("data folder not writable: {refused}");
    }
    rooted::take_over();
    let sdl = match sdl::Sdl::load() {
        Ok(sdl) => sdl,
        Err(e) => {
            trouble::without_a_window(&e);
            return 1;
        }
    };
    // SDL-webOS hints: Nightjar handles Back and Exit itself, and the pointer hides after five
    // idle seconds. Keys that open another app stay with webOS (SDL_WEBOS_ACCESS_POLICY_
    // KEYACTION_LAUNCH_APP is left alone), so the remote's settings key shows the TV's settings
    // over a game too; on webOS 26 a controller's View button may then open LG's Gaming Portal.
    for (name, value) in [
        ("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK", "true"),
        ("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT", "true"),
        ("SDL_WEBOS_CURSOR_SLEEP_TIME", "5000"),
        ("SDL_WEBOS_CURSOR_FREQUENCY", "120"),
        ("SDL_WEBOS_CURSOR_CALIBRATION_DISABLE", "true"),
        // webOS lists its own remote as a controller, which the PC would get as a player.
        ("SDL_GAMECONTROLLER_IGNORE_DEVICES", sdl::SMART_REMOTE),
        ("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1"),
        ("SDL_VIDEO_ALLOW_SCREENSAVER", "1"),
        ("SDL_VIDEO_EGL_ALLOW_TRANSPARENCY", "1"),
    ] {
        sdl.hint(name, value);
    }
    // SAFETY: SDL_Init on the main thread before any other SDL call.
    let rc = unsafe {
        (sdl.init)(
            sdl::INIT_VIDEO | sdl::INIT_EVENTS | sdl::INIT_JOYSTICK | sdl::INIT_GAMECONTROLLER,
        )
    };
    if rc != 0 {
        trouble::without_a_window(&format!("video did not start: {}", sdl.error()));
        return 1;
    }
    sdl::enable_audio();
    sdl.enable_wake();
    // NDL starts once SDL's video is up and before the window, in moonlight-tv's order with this
    // same SDL-webOS: NDL drives the video plane through the SDL it links, and started before
    // SDL_Init it refuses every load later ("player is not loaded").
    let multichannel = match ndl::media_path() {
        ndl::MediaPath::DirectMedia => match ndl::ndl().and_then(|n| n.init(APP_ID).map(|()| n)) {
            Ok(n) => n.multichannel(),
            Err(e) => {
                logf!("{e}");
                false
            }
        },
        // Legacy TVs start NDL v1 per stream, in the decoder; stereo only.
        ndl::MediaPath::Legacy => {
            logf!("legacy NDL v1 TV: H.264 up to the decoder's limit, stereo audio");
            decoder_limit::ask_the_tv();
            false
        }
        ndl::MediaPath::Unavailable => {
            if let Err(e) = ndl::ndl() {
                logf!("{e}");
            }
            false
        }
    };
    let mut gfx = match gfx::Gfx::new(&sdl) {
        Ok(gfx) => gfx,
        Err(e) => {
            trouble::without_a_window(&e);
            logf!(
                "On webOS 24 and later a failed window usually means Developer Mode's jail lost its settings after a firmware update: turn Developer Mode off, restart the TV and turn it on again."
            );
            ndl::shutdown();
            sdl.disable_wake();
            // SAFETY: SDL was initialised above.
            unsafe { (sdl.quit)() };
            log::flush();
            return 1;
        }
    };
    let mut controllers = Vec::new();
    let mut app = loop {
        let mut error = match app::App::new(&sdl, multichannel, gfx.egui.clone()) {
            Ok(app) => break app,
            Err(e) => e,
        };
        logf!("the PC list could not open: {error}");
        locale::speak();
        let dir = paths::data_dir();
        loop {
            let trouble = trouble::of(&dir, &error);
            match trouble::ask(&sdl, &mut gfx, &trouble, &mut controllers) {
                trouble::Choice::TryAgain => break,
                trouble::Choice::PairAgain => match trouble::put_key_aside(&dir) {
                    Ok(()) => break,
                    Err(e) => {
                        logf!("the old pairing key could not be moved: {e}");
                        error = e.to_string();
                    }
                },
                trouble::Choice::Close => {
                    ndl::shutdown();
                    gfx.destroy(&sdl);
                    sdl.disable_wake();
                    // SAFETY: as above.
                    unsafe { (sdl.quit)() };
                    log::flush();
                    return 1;
                }
            }
        }
    };
    for event in &controllers {
        app.sdl_event(event);
    }
    while !app.quit {
        let wait = app.wait_ms();
        let first = if wait == 0 {
            sdl.poll()
        } else {
            sdl.wait(wait)
        };
        if let Some(event) = first {
            app.sdl_event(&event);
            while let Some(event) = sdl.poll() {
                app.sdl_event(&event);
            }
        }
        app.pump();
        if app.quit {
            break;
        }
        app.set_window(gfx.pointer_area(&sdl));
        if app.needs_frame() {
            let transparent = app.transparent();
            let events = app.take_input();
            let outcome = gfx.frame(&sdl, transparent, events, |ui| app.draw(ui));
            app.after_frame(outcome);
        }
    }
    logf!("exiting");
    if !app.shutdown() || !ndl::shutdown() {
        // A TV call still owns the decoder and may be inside SDL. Do not run
        // destructors or native exit hooks underneath it. The OS reclaims both.
        logf!("shutdown: TV still busy, leaving native cleanup to the system");
        log::flush();
        // SAFETY: settings and logs have been saved and the process is exiting.
        unsafe { libc::_exit(0) }
    }
    gfx.destroy(&sdl);
    sdl.disable_wake();
    let _audio_shutdown = sdl::disable_audio();
    // SAFETY: last SDL call; both wake and legacy audio guards are closed above.
    unsafe { (sdl.quit)() };
    log::flush();
    0
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn the_tv_app_offers_no_package_of_its_own() {
        assert!(!(super::platform_hooks().self_update_checks)());
    }
}
