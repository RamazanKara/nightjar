//! The display configuration calls behind the HDR switch. Windows 11 24H2 has HDR of its own
//! (`GET_ADVANCED_COLOR_INFO_2`, `SET_HDR_STATE`); older versions only "advanced color", which can
//! also be wide-gamut SDR and must not be read as HDR. The host reads the same bits in
//! `rust/windows/display/src/display/color_state.rs`. The windows crate lacks the newer structures.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HWND, LUID, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

use super::{ScreenHdr, Screens};

const GET_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(15);
const SET_HDR_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(16);
const MODE_HDR: u32 = 2;

/// `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO` and its successor, which adds `active_mode`.
#[repr(C)]
#[derive(Default)]
struct ColorInfo {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    encoding: u32,
    bits_per_channel: u32,
}

#[repr(C)]
#[derive(Default)]
struct ColorInfo2 {
    info: ColorInfo,
    active_mode: u32,
}

/// `DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE` and `DISPLAYCONFIG_SET_HDR_STATE` alike.
#[repr(C)]
struct SetState {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    enabled: u32,
}

fn modern(flags: u32, mode: u32) -> ScreenHdr {
    ScreenHdr {
        supported: flags & (1 << 4) != 0,
        by_policy: flags & (1 << 3) != 0,
        on: mode == MODE_HDR,
        asked: flags & (1 << 5) != 0,
    }
}

fn legacy(flags: u32) -> ScreenHdr {
    // Wide color enforced: the screen's advanced color is managed SDR.
    let wide = flags & 4 != 0;
    let on = flags & 2 != 0 && !wide;
    ScreenHdr { supported: flags & 1 != 0 && !wide, by_policy: flags & 8 != 0, on, asked: on }
}

fn header<T>(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, (adapter, id): (LUID, u32)) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size_of::<T>() as u32, adapterId: adapter, id }
}

fn check(code: i32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(format!("Windows error {code}")) }
}

/// NOT_SUPPORTED, INVALID_PARAMETER, CALL_NOT_IMPLEMENTED: this Windows has no such call.
fn missing(code: i32) -> bool {
    matches!(code, 50 | 87 | 120)
}

/// The state, and whether Windows has HDR's own calls.
fn query(target: (LUID, u32)) -> Result<(ScreenHdr, bool), String> {
    let mut info = ColorInfo2 {
        info: ColorInfo { header: header::<ColorInfo2>(GET_COLOR_INFO_2, target), ..Default::default() },
        ..Default::default()
    };
    // SAFETY: the structure has the layout, type and size its header names, and outlives the call.
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut info.info.header) };
    if code == 0 {
        return Ok((modern(info.info.flags, info.active_mode), true));
    }
    if !missing(code) {
        check(code)?;
    }
    let mut info = ColorInfo {
        header: header::<ColorInfo>(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, target),
        ..Default::default()
    };
    // SAFETY: as above.
    check(unsafe { DisplayConfigGetDeviceInfo(&mut info.header) })?;
    Ok((legacy(info.flags), false))
}

/// The screens in use, as their source (a desktop) and target (a screen).
fn paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>, String> {
    // A screen coming or going between the two calls makes the lists too short.
    for _ in 0..5 {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: the counts are written during the call only.
        check(unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) }.0 as i32)?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: both lists have the length their counts say.
        let code: WIN32_ERROR = unsafe {
            QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None)
        };
        if code == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        check(code.0 as i32)?;
        paths.truncate(path_count as usize);
        return Ok(paths);
    }
    Err("the screens keep changing".to_owned())
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn target_of(path: &DISPLAYCONFIG_PATH_INFO) -> (LUID, u32) {
    (path.targetInfo.adapterId, path.targetInfo.id)
}

fn device_path(target: (LUID, u32)) -> Option<String> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, target),
        ..Default::default()
    };
    // SAFETY: the structure's type and size are in its header, and it outlives the call.
    check(unsafe { DisplayConfigGetDeviceInfo(&mut name.header) }).ok()?;
    Some(text(&name.monitorDevicePath)).filter(|path| !path.is_empty())
}

/// The screen `window` (an `HWND`) is on. Of duplicated screens the first, as SDL has it.
fn target_under(window: *mut c_void) -> Option<(LUID, u32)> {
    let mut monitor = MONITORINFOEXW::default();
    monitor.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: a query about a window of this process; the size says which structure it is.
    unsafe {
        let handle = MonitorFromWindow(HWND(window), MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(handle, (&raw mut monitor).cast()).as_bool() {
            return None;
        }
    }
    let wanted = text(&monitor.szDevice);
    let path = paths().ok()?.into_iter().find(|path| {
        let source = (path.sourceInfo.adapterId, path.sourceInfo.id);
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, source),
            ..Default::default()
        };
        // SAFETY: the structure's type and size are in its header, and it outlives the call.
        unsafe { DisplayConfigGetDeviceInfo(&mut name.header) == 0 && text(&name.viewGdiDeviceName) == wanted }
    })?;
    Some(target_of(&path))
}

/// The screen under `window` by its device path, and what Windows says of it now.
pub fn look(window: *mut c_void) -> Option<(String, ScreenHdr)> {
    let target = target_under(window)?;
    Some((device_path(target)?, query(target).ok()?.0))
}

/// Whether `peak` (cd/m2) is above the white Windows shows SDR with on `window`'s screen: SDL finds
/// HDR only there. Yes where Windows does not say.
pub fn above_sdr_white(window: *mut c_void, peak: f32) -> bool {
    let Some(target) = target_under(window) else { return true };
    let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: header::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, target),
        ..Default::default()
    };
    // SAFETY: the structure's type and size are in its header, and it outlives the call.
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) };
    code != 0 || above_white(peak, white.SDRWhiteLevel)
}

/// Windows counts the white in thousandths of 80 cd/m2.
fn above_white(peak: f32, level: u32) -> bool {
    peak > level as f32 * 80.0 / 1000.0
}

/// Windows' own answers.
pub struct Desktop;

impl Desktop {
    fn target(screen: &str) -> Result<Option<(LUID, u32)>, String> {
        let same = |target: &(LUID, u32)| device_path(*target).is_some_and(|path| path.eq_ignore_ascii_case(screen));
        Ok(paths()?.iter().map(target_of).find(same))
    }
}

impl Screens for Desktop {
    fn state(&self, screen: &str) -> Result<Option<ScreenHdr>, String> {
        Self::target(screen)?.map(|target| query(target).map(|(state, _)| state)).transpose()
    }

    fn set(&self, screen: &str, on: bool) -> Result<(), String> {
        let target = Self::target(screen)?.ok_or("the screen is gone")?;
        // HDR's own call where there is one: the older one would also move wide-gamut SDR.
        let kind = if query(target)?.1 { SET_HDR_STATE } else { DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE };
        let state = SetState { header: header::<SetState>(kind, target), enabled: u32::from(on) };
        // SAFETY: the structure has the layout, type and size its header names, and outlives the call.
        check(unsafe { DisplayConfigSetDeviceInfo(&state.header) })
    }

    fn remote_session(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
    }

    fn on_battery(&self) -> bool {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: the structure is written during the call only.
        unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0
    }
}

/// Whether the HDR of `window`'s screen can be switched here at all, for the setting's row.
pub fn switchable(window: *mut c_void) -> bool {
    !Desktop.remote_session() && look(window).is_some_and(|(_, state)| can_switch(state, Desktop.on_battery()))
}

/// On battery Windows can keep HDR off for a while: the setting does not come and go with the charger.
fn can_switch(state: ScreenHdr, on_battery: bool) -> bool {
    state.supported && (!state.by_policy || on_battery)
}

/// `state` for a problem report.
pub fn describe(state: Option<ScreenHdr>) -> &'static str {
    match state {
        None => "Windows did not say what its screen can show",
        Some(ScreenHdr { on: true, .. }) => "its screen shows HDR",
        Some(ScreenHdr { supported: false, .. }) => "its screen has no HDR",
        Some(ScreenHdr { by_policy: true, .. }) => "a system policy or battery saving keeps its screen's HDR off",
        Some(ScreenHdr { asked: true, .. }) => "its screen has \"Use HDR\" on and shows SDR",
        Some(_) => "its screen can show HDR and has it off",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_the_sdks_sizes() {
        assert_eq!(size_of::<ColorInfo>(), 32);
        assert_eq!(size_of::<ColorInfo2>(), 36);
        assert_eq!(std::mem::offset_of!(ColorInfo2, active_mode), 32);
        assert_eq!(size_of::<SetState>(), 24);
        assert_eq!(std::mem::offset_of!(SetState, enabled), 20);
    }

    #[test]
    fn wide_gamut_sdr_is_not_hdr() {
        // Automatic color management: advanced color active, HDR supported, mode WCG.
        let managed = modern(1 | 2 | 16 | 64 | 128, 1);
        assert_eq!(managed, ScreenHdr { supported: true, by_policy: false, on: false, asked: false });
        assert!(modern(1 | 2 | 16 | 32, MODE_HDR).on);
        assert!(!modern(1 | 2 | 64 | 128, 1).supported, "a wide-gamut screen without HDR");
        let older = legacy(1 | 2 | 4);
        assert_eq!(older, ScreenHdr::default());
        assert_eq!(legacy(3), ScreenHdr { supported: true, by_policy: false, on: true, asked: true });
    }

    #[test]
    fn a_screen_kept_off_on_battery_keeps_its_setting() {
        for state in [modern(1 | 8 | 16, 0), legacy(1 | 8)] {
            assert!(state.by_policy && state.supported);
            assert!(can_switch(state, true) && !can_switch(state, false));
        }
        assert!(!can_switch(modern(1 | 8, 0), true), "a screen without HDR");
    }

    #[test]
    fn a_screen_no_brighter_than_sdr_white_has_no_hdr_to_show() {
        assert!(above_white(400.0, 3000));
        assert!(!above_white(240.0, 3000) && !above_white(200.0, 3000));
    }

    #[test]
    fn only_a_missing_call_falls_back() {
        assert!([50, 87, 120].into_iter().all(missing));
        assert!(![5, 31, 1167].into_iter().any(missing));
    }

    /// The real screens, for a PC that is locked at first.
    struct Locked(std::sync::atomic::AtomicBool);

    impl Screens for Locked {
        fn state(&self, screen: &str) -> Result<Option<ScreenHdr>, String> {
            Desktop.state(screen)
        }
        fn set(&self, screen: &str, on: bool) -> Result<(), String> {
            if !on && self.0.load(std::sync::atomic::Ordering::Relaxed) { Err("Windows error 5".to_owned()) } else { Desktop.set(screen, on) }
        }
        fn remote_session(&self) -> bool {
            Desktop.remote_session()
        }
        fn on_battery(&self) -> bool {
            Desktop.on_battery()
        }
    }

    /// A real screen, for real: a window on one that can show HDR and has it off, SDL's report for
    /// it, and a renderer as an HDR stream has it. Only by hand (`--run-ignored only`): the screen
    /// may go black. `NIGHTJAR_TEST_SCREEN` picks one by a part of its device path.
    #[test]
    #[ignore = "switches a real screen's HDR"]
    fn a_real_screen_goes_to_hdr_and_back() {
        use crate::hdr_switch::{HdrSwitch, Start};
        use crate::sdl;
        use sdl3_sys::everything::*;
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let wanted = std::env::var("NIGHTJAR_TEST_SCREEN").unwrap_or_default().to_lowercase();
        let dir = std::env::temp_dir().join(format!("nightjar-hdr-real-{}", std::process::id()));
        // SAFETY: SDL lives on this test's thread from here to SDL_Quit; what is made is destroyed.
        unsafe {
            assert!(SDL_Init(SDL_INIT_VIDEO), "{}", sdl::error());
            let mut count = 0;
            let displays = SDL_GetDisplays(&mut count);
            let mut found = None;
            for index in 0..count as usize {
                let at = SDL_WINDOWPOS_CENTERED_DISPLAY(*displays.add(index));
                let window = SDL_CreateWindow(c"Nightjar HDR check".as_ptr(), 480, 270, SDL_WINDOW_NOT_FOCUSABLE | SDL_WINDOW_HIDDEN);
                SDL_SetWindowPosition(window, at, at);
                SDL_SyncWindow(window);
                let screen = sdl::window_screen(window);
                eprintln!("display {index}: {}", describe(screen.as_ref().map(|(_, state)| *state)));
                match screen.filter(|(screen, _)| screen.to_lowercase().contains(&wanted)) {
                    Some((screen, state)) if found.is_none() && state.supported && !state.on && !state.asked => {
                        SDL_ShowWindow(window);
                        found = Some((window, screen, state));
                    }
                    _ => SDL_DestroyWindow(window),
                }
            }
            SDL_free(displays.cast());
            let (window, screen, before) = found.expect("a screen that can show HDR and has it off");
            let mode = || {
                let mode = SDL_GetDesktopDisplayMode(SDL_GetDisplayForWindow(window)).as_ref().unwrap();
                (mode.w, mode.h, mode.refresh_rate)
            };
            let size = mode();
            let frame = || {
                let mut event: SDL_Event = std::mem::zeroed();
                while SDL_PollEvent(&mut event) {
                    if SDL_EventType(event.r#type) == SDL_EVENT_WINDOW_HDR_STATE_CHANGED {
                        eprintln!("  SDL: HDR {}, {}", event.window.data1, sdl::window_hdr_levels(event.window.windowID));
                    }
                }
                std::thread::sleep(Duration::from_millis(16));
            };
            let make_renderer = || {
                let props = SDL_CreateProperties();
                SDL_SetPointerProperty(props, SDL_PROP_RENDERER_CREATE_WINDOW_POINTER, window.cast());
                SDL_SetStringProperty(props, SDL_PROP_RENDERER_CREATE_NAME_STRING, c"direct3d11".as_ptr());
                SDL_SetNumberProperty(props, SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER, i64::from(SDL_COLORSPACE_SRGB_LINEAR.0));
                let renderer = SDL_CreateRendererWithProperties(props);
                SDL_DestroyProperties(props);
                assert!(!renderer.is_null(), "{}", sdl::error());
                renderer
            };

            let screens = Arc::new(Locked(false.into()));
            let mut switch = HdrSwitch::new(dir.clone(), screens.clone(), Arc::new(|| {}));
            let mut peak = None;
            // The first time the window can still have the HDR of the screen it opened on. The
            // second time its renderer is older than the switch. The third time the PC is locked
            // when the stream ends.
            for round in ["the first stream", "an older renderer", "a locked PC"] {
                eprintln!("{round}: SDL says HDR {} before", sdl::compositor_window_hdr(window));
                switch.new_start();
                let older = (round == "an older renderer").then(&make_renderer);
                screens.0.store(round == "a locked PC", Ordering::Relaxed);
                let begun = Instant::now();
                let (mut longest, mut rereads) = (Duration::ZERO, 0);
                let done = loop {
                    assert!(begun.elapsed() < Duration::from_secs(20), "the start never ended");
                    let asked = Instant::now();
                    let start = switch.start(|| sdl::window_screen(window), || sdl::window_screen_lit(window), asked);
                    if start == (Start::Wait { reread: true }) {
                        rereads += 1;
                        sdl::reread_displays(window);
                    }
                    longest = longest.max(asked.elapsed());
                    if !matches!(start, Start::Wait { .. }) {
                        break start;
                    }
                    frame();
                };
                let waited = begun.elapsed();
                let on = Desktop.state(&screen);
                let renderer = older.unwrap_or_else(&make_renderer);
                let (shown, caps) = (sdl::hdr_available(renderer), sdl::display_caps(renderer));
                let size_on = mode();
                for _ in 0..90 {
                    SDL_RenderClear(renderer);
                    SDL_RenderPresent(renderer);
                    frame();
                }
                let leaving = Instant::now();
                loop {
                    switch.step(true, false, Instant::now());
                    if !switch.busy() {
                        break;
                    }
                    assert!(leaving.elapsed() < Duration::from_secs(20), "the way back never ended");
                    frame();
                }
                let mut late = false;
                if screens.0.swap(false, Ordering::Relaxed) {
                    assert!(Desktop.state(&screen).is_ok_and(|state| state.is_some_and(|state| state.on)) && switch.something_noted());
                    eprintln!("  locked, still in HDR; unlocked now");
                    while switch.something_noted() || switch.busy() {
                        assert!(leaving.elapsed() < Duration::from_secs(20), "nobody tried again");
                        switch.step(true, false, Instant::now());
                        frame();
                    }
                    late = switch.take_late_notice();
                }
                let left = leaving.elapsed();
                for _ in 0..60 {
                    frame();
                }
                let after = Desktop.state(&screen);
                let (size_after, sdl_after) = (mode(), sdl::compositor_window_hdr(window));
                SDL_DestroyRenderer(renderer);

                eprintln!("{done:?} after {} ms, {rereads} rereads, the longest question {} ms; back after {} ms", waited.as_millis(), longest.as_millis(), left.as_millis());
                eprintln!("mode {size:?} -> {size_on:?} -> {size_after:?}; renderer HDR {shown}, {caps:?}; SDL says HDR {sdl_after} afterwards");
                assert_eq!(done, Start::Go);
                assert!(on.is_ok_and(|state| state.is_some_and(|state| state.on)));
                assert!(shown, "an HDR stream's renderer shows HDR");
                assert_eq!(*peak.get_or_insert(caps.max_centinits), caps.max_centinits, "the brightness of the switched screen");
                assert_eq!(after, Ok(Some(before)));
                assert!(!sdl_after && !switch.something_noted());
                assert_eq!(late, round == "a locked PC", "the player hears of a late way back");
                assert_eq!((size_on, size_after), (size, size));
            }
            switch.finish();
            SDL_DestroyWindow(window);
            SDL_Quit();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
