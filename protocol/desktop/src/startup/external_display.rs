//! External display detection for launcher profiles. SDL may see only one display on a docked
//! handheld or a laptop with its lid closed, so also ask the platform about physical outputs.

use crate::config::Profiles;
use std::cell::Cell;
use std::time::{Duration, Instant};

/// Refresh at startup, hotplug, resume and launch. Throttle the idle launcher fallback and
/// skip all display queries when no profile is bound.
pub(crate) fn refresh(profiles: &mut Profiles, force: bool) -> bool {
    check(profiles, force, connected)
}

fn check(profiles: &mut Profiles, force: bool, detect: impl FnOnce() -> bool) -> bool {
    thread_local! {
        static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    if profiles.external.is_none() {
        LAST.set(None);
        profiles.external_session.update(false);
        return false;
    }
    if !force
        && LAST
            .get()
            .is_some_and(|last| last.elapsed() < Duration::from_secs(1))
    {
        return false;
    }
    LAST.set(Some(Instant::now()));
    let before = profiles.external_session;
    profiles.external_session.update(detect());
    before != profiles.external_session
}

fn connected() -> bool {
    let mut count = 0;
    // SAFETY: on SDL's main thread. SDL owns the display data, we free only its ID array.
    unsafe {
        let ids = sdl3_sys::everything::SDL_GetDisplays(&mut count);
        sdl3_sys::everything::SDL_free(ids.cast());
    }
    count > 1 || external_output()
}

#[cfg(target_os = "linux")]
fn external_output() -> bool {
    std::fs::read_dir("/sys/class/drm").is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            wired_connector(&entry.file_name().to_string_lossy())
                && std::fs::read_to_string(entry.path().join("status"))
                    .is_ok_and(|status| status.trim() == "connected")
        })
    })
}

#[cfg(any(target_os = "linux", test))]
fn wired_connector(name: &str) -> bool {
    ["-HDMI-", "-DP-", "-DVI-", "-VGA-"]
        .iter()
        .any(|kind| name.contains(kind))
}

#[cfg(target_os = "ios")]
fn external_output() -> bool {
    nightjar_desktop_media::ios_bridge::monitor::available()
}

#[cfg(target_os = "tvos")]
fn external_output() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn external_output() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayIsBuiltin(display: u32) -> u32;
    }
    let mut displays = [0; 16];
    let mut count = 0;
    // SAFETY: the array has space for max display IDs, read only after a successful query.
    unsafe {
        CGGetOnlineDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count) == 0
            && displays[..count as usize]
                .iter()
                .any(|id| CGDisplayIsBuiltin(*id) == 0)
    }
}

#[cfg(windows)]
fn external_output() -> bool {
    use windows::Win32::Devices::Display::*;
    let (mut paths, mut modes) = (0, 0);
    // SAFETY: both arrays are sized for the counts passed to QueryDisplayConfig. If a
    // hotplug races this query, ignore partial data and let the next launcher check retry.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).is_err() {
            return false;
        }
        let mut active = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            active.as_mut_ptr(),
            &mut modes,
            info.as_mut_ptr(),
            None,
        )
        .is_ok()
            && active[..paths as usize].iter().any(|path| {
                matches!(
                    path.targetInfo.outputTechnology,
                    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_USB_TUNNEL
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15
                )
            })
    }
}

#[test]
fn handheld_connectors_exclude_the_internal_panel_and_virtual_outputs() {
    for name in ["card0-HDMI-A-1", "card1-DP-2", "card1-DP-2-1"] {
        assert!(wired_connector(name));
    }
    for name in [
        "card1-eDP-1",
        "card0-DSI-1",
        "card0-Virtual-1",
        "card0-LVDS-1",
    ] {
        assert!(!wired_connector(name));
    }
}

#[test]
fn launcher_refreshes_on_hotplug_and_keeps_manual_choice_on_resume() {
    let mut profiles = Profiles::default();
    let local = profiles.create("Local", Default::default()).unwrap();
    let tv = profiles.create("TV", Default::default()).unwrap();
    profiles.choose(Some(local));
    assert!(!check(&mut profiles, true, || panic!(
        "Off must skip detection"
    )));
    profiles.bind_external(Some(tv));
    assert!(check(&mut profiles, false, || true));
    assert_eq!(profiles.active_choice(), Some(tv));
    profiles.choose(None);
    assert!(!check(&mut profiles, true, || true));
    assert_eq!(profiles.active_choice(), None);
    assert!(check(&mut profiles, true, || false));
    assert_eq!(profiles.active_choice(), Some(local));
    assert!(check(&mut profiles, true, || true));
    assert_eq!(profiles.active_choice(), Some(tv));
    profiles.delete(tv);
    assert_eq!(profiles.active_choice(), Some(local));
}
