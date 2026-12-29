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

fn check(profiles: &mut Profiles, force: bool, detect: impl FnOnce() -> Option<bool>) -> bool {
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
    // A hotplug can invalidate a query in flight. Only an observed disconnection ends
    // the session (and discards a manual pick).
    if let Some(connected) = detect() {
        profiles.external_session.update(connected);
    }
    before != profiles.external_session
}

// Use SDL only where we lack a native answer. Two displays can also be two built-in
// panels, a wireless receiver, or a virtual output.
#[cfg(any(target_os = "linux", target_os = "ios"))]
fn sdl_displays() -> Option<bool> {
    let mut count = 0;
    // SAFETY: on SDL's main thread. SDL owns the display data, we free only its ID array.
    unsafe {
        let ids = sdl3_sys::everything::SDL_GetDisplays(&mut count);
        sdl3_sys::everything::SDL_free(ids.cast());
    }
    (count > 0).then_some(count > 1)
}

#[cfg(target_os = "linux")]
fn connected() -> Option<bool> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return sdl_displays();
    };
    drm_connected(entries)
}

#[cfg(target_os = "linux")]
fn drm_connected(entries: std::fs::ReadDir) -> Option<bool> {
    let mut have_connectors = false;
    let mut disconnected = Some(false);
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        have_connectors = true;
        if wired_connector(&name) {
            match std::fs::read_to_string(entry.path().join("status"))
                .as_deref()
                .map(str::trim)
            {
                Ok("connected") => return Some(true),
                // Unused ports can report "unknown" indefinitely, even after HDMI disconnects.
                Ok(_) => (),
                Err(_) => disconnected = None,
            }
        }
    }
    if have_connectors {
        disconnected
    } else {
        sdl_displays()
    }
}

#[cfg(any(target_os = "linux", test))]
fn wired_connector(name: &str) -> bool {
    ["-HDMI-", "-DP-", "-DVI-", "-VGA-"]
        .iter()
        .any(|kind| name.contains(kind))
}

#[cfg(target_os = "ios")]
fn connected() -> Option<bool> {
    use nightjar_desktop_media::ios_bridge::monitor;
    // Before accessory registration, UIKit can supply a scene directly. SDL also
    // sees screens hosting the app's own window without a separate monitor scene.
    if monitor::available() || monitor::scene(std::ptr::null_mut()).is_some() {
        Some(true)
    } else {
        sdl_displays()
    }
}

#[cfg(target_os = "tvos")]
fn connected() -> Option<bool> {
    Some(false)
}

#[cfg(target_os = "macos")]
fn connected() -> Option<bool> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayIsBuiltin(display: u32) -> u32;
    }
    let mut displays = [0; 16];
    let mut count = 0;
    // SAFETY: the array has space for max display IDs, read only after a successful query.
    unsafe {
        let status =
            CGGetOnlineDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count);
        (status == 0 && count > 0).then(|| {
            displays[..count as usize]
                .iter()
                .any(|id| CGDisplayIsBuiltin(*id) == 0)
        })
    }
}

#[cfg(windows)]
fn connected() -> Option<bool> {
    use windows::Win32::Devices::Display::*;
    let (mut paths, mut modes) = (0, 0);
    // SAFETY: both arrays are sized for the counts passed to QueryDisplayConfig. If a
    // hotplug races this query, ignore partial data and let the next launcher check retry.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).is_err()
            || paths == 0
        {
            return None;
        }
        let mut active = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let status = QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            active.as_mut_ptr(),
            &mut modes,
            info.as_mut_ptr(),
            None,
        );
        (status.is_ok() && paths > 0).then(|| {
            active[..paths as usize]
                .iter()
                .any(|path| wired_output(path.targetInfo.outputTechnology))
        })
    }
}

#[cfg(windows)]
fn wired_output(
    technology: windows::Win32::Devices::Display::DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY,
) -> bool {
    use windows::Win32::Devices::Display::*;
    // USB docks (including DisplayLink) are wired even when driven indirectly.
    matches!(
        technology,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_USB_TUNNEL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED
    )
}

#[cfg(windows)]
#[test]
fn windows_accepts_usb_docks_but_excludes_virtual_wireless_and_internal_paths() {
    use windows::Win32::Devices::Display::*;
    assert!(wired_output(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED));
    assert!(wired_output(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI));
    assert!(!wired_output(
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL
    ));
    assert!(!wired_output(DISPLAYCONFIG_OUTPUT_TECHNOLOGY_MIRACAST));
    assert!(!wired_output(
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn an_unknown_port_does_not_mask_hdmi_unplug() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("nightjar-drm-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let hdmi = root.join("card0-HDMI-A-1");
    let dp = root.join("card0-DP-1");
    fs::create_dir(&hdmi).unwrap();
    fs::create_dir(&dp).unwrap();
    let detect = || drm_connected(fs::read_dir(&root).unwrap());
    fs::write(dp.join("status"), "unknown\n").unwrap();
    fs::write(hdmi.join("status"), "connected\n").unwrap();
    assert_eq!(detect(), Some(true));
    fs::write(hdmi.join("status"), "disconnected\n").unwrap();
    assert_eq!(detect(), Some(false));
    fs::remove_file(dp.join("status")).unwrap();
    assert_eq!(detect(), None);
    fs::remove_dir_all(root).unwrap();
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
    assert!(check(&mut profiles, false, || Some(true)));
    assert_eq!(profiles.active_choice(), Some(tv));
    profiles.choose(None);
    assert!(!check(&mut profiles, true, || None));
    assert_eq!(profiles.active_choice(), None);
    assert!(!check(&mut profiles, true, || Some(true)));
    assert_eq!(profiles.active_choice(), None);
    assert!(check(&mut profiles, true, || Some(false)));
    assert_eq!(profiles.active_choice(), Some(local));
    assert!(check(&mut profiles, true, || Some(true)));
    assert_eq!(profiles.active_choice(), Some(tv));
    profiles.delete(tv);
    assert_eq!(profiles.active_choice(), Some(local));
}
