//! OS power probes and actions (`InitiateShutdownW`/`SetSuspendState` on Windows, `logind`
//! over D-Bus on Linux, `pmset` on macOS), re-exporting pure types from
//! `nightjar-desktop-config::power_types`.

use std::sync::mpsc::{Receiver, channel};

pub use nightjar_desktop_config::power_types::Offer;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
use nightjar_desktop_config::power_types::PowerAction;
#[cfg(any(target_os = "linux", test))]
use nightjar_desktop_config::power_types::logind_offer;
#[cfg(any(windows, test))]
use nightjar_desktop_config::power_types::windows_offers;

/// What this PC offers, asked off the UI thread; `waker` wakes the UI once it is known.
pub fn probe(waker: crate::hosts::Waker) -> Receiver<Vec<Offer>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let offers = offers();
        eprintln!(
            "nightjar: power offers {:?}",
            offers.iter().map(|o| o.action).collect::<Vec<_>>()
        );
        let _ = tx.send(offers);
        waker();
    });
    rx
}

/// Asks the system for `offer` off the UI thread (logind may wait on its password prompt, and
/// Windows' sleep returns only on wake); the answer arrives on the receiver.
pub fn request(offer: Offer, waker: crate::hosts::Waker) -> Receiver<Result<(), String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(perform(offer));
        waker();
    });
    rx
}

#[cfg(windows)]
fn offers() -> Vec<Offer> {
    use windows::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: a struct for the call to fill in.
    if !unsafe { GetPwrCapabilities(&mut caps) } {
        eprintln!(
            "nightjar: power capabilities unknown: {}",
            windows::core::Error::from_thread().message()
        );
        return windows_offers(false);
    }
    windows_offers(caps.SystemS1 || caps.SystemS2 || caps.SystemS3)
}

#[cfg(target_os = "linux")]
fn offers() -> Vec<Offer> {
    use zbus::blocking::{Proxy, connection::Builder};
    let manager = (|| -> zbus::Result<Proxy<'static>> {
        let connection = Builder::system()?
            .method_timeout(std::time::Duration::from_secs(5))
            .build()?;
        Proxy::new_owned(
            connection,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
    })();
    let manager = match manager {
        Ok(manager) => manager,
        Err(e) => {
            eprintln!("nightjar: logind not reachable: {e}");
            return Vec::new();
        }
    };
    PowerAction::ALL
        .into_iter()
        .filter_map(|action| {
            let answer = manager
                .call::<_, _, String>(action.login1_can(), &())
                .map_err(|e| eprintln!("nightjar: {}: {e}", action.login1_can()))
                .ok();
            logind_offer(action, answer.as_deref())
        })
        .collect()
}

#[cfg(windows)]
fn perform(offer: Offer) -> Result<(), String> {
    let action = offer.action;
    use windows::Win32::System::Power::SetSuspendState;
    use windows::Win32::System::Shutdown::{
        InitiateShutdownW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER,
        SHTDN_REASON_MINOR_OTHER, SHUTDOWN_FLAGS,
    };
    enable_shutdown_privilege()?;
    match action.shutdown_flags() {
        Some(flags) => {
            let reason =
                SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
            // SAFETY: no machine name (this PC) and no message; plain values otherwise.
            let error = unsafe { InitiateShutdownW(None, None, 0, SHUTDOWN_FLAGS(flags), reason) };
            match error {
                0 => Ok(()),
                code => Err(
                    windows::core::Error::from(windows::core::HRESULT::from_win32(code)).message(),
                ),
            }
        }
        // SAFETY: plain values: sleep, not hibernate, not forced, wake events stay on.
        None => match unsafe { SetSuspendState(false, false, false) } {
            true => Ok(()),
            false => Err(windows::core::Error::from_thread().message()),
        },
    }
}

#[cfg(windows)]
fn enable_shutdown_privilege() -> Result<(), String> {
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, LUID,
    };
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of this process and a handle to fill in.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    }
    .map_err(|e| e.message())?;
    let result = (|| {
        let mut luid = LUID::default();
        // SAFETY: a constant privilege name and a LUID to fill in.
        unsafe { LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid) }
            .map_err(|e| e.message())?;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // SAFETY: the token opened above for adjusting, and one privilege that lives across the call.
        unsafe { AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None) }
            .map_err(|e| e.message())?;
        // SAFETY: reads this thread's last error, set by the call above.
        if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
            return Err(windows::core::Error::from(ERROR_NOT_ALL_ASSIGNED.to_hresult()).message());
        }
        Ok(())
    })();
    // SAFETY: the token opened above, closed once.
    let _ = unsafe { CloseHandle(token) };
    result
}

/// A friendly logind failure line: timeouts mean the password prompt was never answered (the
/// interactive wait is bounded, currently 120 s, with no cancel), refusals mean logind said
/// no; raw zbus text stays in the log line for diagnosis.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn logind_error_text(error: &str, interactive: bool) -> String {
    let lower = error.to_ascii_lowercase();
    let plain = if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("timedout")
    {
        if interactive {
            "logind did not answer in time — the authentication prompt may have been missed or timed out. Nothing was done."
        } else {
            "logind did not answer in time. Nothing was done."
        }
    } else if lower.contains("accessdenied")
        || lower.contains("not authorized")
        || lower.contains("authentication")
    {
        "logind refused: this user is not allowed to do that right now."
    } else if lower.contains("no such")
        || lower.contains("serviceunknown")
        || lower.contains("not found")
        || lower.contains("was not provided")
    {
        "logind is not available on this system."
    } else {
        return format!("logind failed: {error}");
    };
    format!("{plain} ({error})")
}

#[cfg(target_os = "linux")]
fn perform(offer: Offer) -> Result<(), String> {
    use zbus::blocking::{Proxy, connection::Builder};
    let wait = std::time::Duration::from_secs(if offer.interactive { 120 } else { 5 });
    let call = || -> zbus::Result<()> {
        let connection = Builder::system()?.method_timeout(wait).build()?;
        let manager = Proxy::new(
            &connection,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )?;
        manager.call::<_, _, ()>(offer.action.login1_method(), &(offer.interactive,))
    };
    call().map_err(|e| logind_error_text(&e.to_string(), offer.interactive))
}

#[cfg(target_os = "macos")]
fn offers() -> Vec<Offer> {
    vec![Offer {
        action: PowerAction::Sleep,
        interactive: false,
    }]
}

#[cfg(target_os = "macos")]
fn perform(offer: Offer) -> Result<(), String> {
    if offer.action != PowerAction::Sleep {
        return Err(crate::strings::tr("This Mac only offers sleep from Nightjar.").into());
    }
    let output = std::process::Command::new("/usr/bin/pmset")
        .arg("sleepnow")
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let reason = if reason.is_empty() {
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        } else {
            reason
        };
        Err(if reason.is_empty() {
            crate::strings::tr("pmset could not put this Mac to sleep.").into()
        } else {
            format!("pmset: {reason}")
        })
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn offers() -> Vec<Offer> {
    Vec::new()
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn perform(_offer: Offer) -> Result<(), String> {
    Err("Device power actions are not supported on iOS.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_action_asks_the_system_for_its_own_thing() {
        let methods: Vec<&str> = PowerAction::ALL.iter().map(|a| a.login1_method()).collect();
        assert_eq!(methods, ["PowerOff", "Reboot", "Suspend"]);
        let flags: Vec<Option<u32>> = PowerAction::ALL
            .iter()
            .map(|a| a.shutdown_flags())
            .collect();
        assert_eq!(flags, [Some(8), Some(4), None]);
        assert!(flags.iter().flatten().all(|f| f & 0x1 == 0 && f & 0x2 == 0));
    }

    #[test]
    fn windows_offers_sleep_only_with_a_sleep_state() {
        let actions = |offers: Vec<Offer>| offers.into_iter().map(|o| o.action).collect::<Vec<_>>();
        assert_eq!(actions(windows_offers(true)), PowerAction::ALL);
        assert_eq!(
            actions(windows_offers(false)),
            [PowerAction::ShutDown, PowerAction::Restart]
        );
        assert!(windows_offers(true).iter().all(|o| !o.interactive));
    }

    #[test]
    fn logind_offers_what_it_allows_and_asks_for_a_password_on_challenge() {
        let methods: Vec<&str> = PowerAction::ALL.iter().map(|a| a.login1_can()).collect();
        assert_eq!(methods, ["CanPowerOff", "CanReboot", "CanSuspend"]);
        let sleep = PowerAction::Sleep;
        assert_eq!(
            logind_offer(sleep, Some("yes")),
            Some(Offer {
                action: sleep,
                interactive: false
            })
        );
        assert_eq!(
            logind_offer(sleep, Some("challenge")),
            Some(Offer {
                action: sleep,
                interactive: true
            })
        );
        for answer in [Some("no"), Some("na"), Some("maybe"), None] {
            assert_eq!(logind_offer(sleep, answer), None, "{answer:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_flags_are_windows_own() {
        use windows::Win32::System::Shutdown::{SHUTDOWN_POWEROFF, SHUTDOWN_RESTART};
        assert_eq!(
            PowerAction::ShutDown.shutdown_flags(),
            Some(SHUTDOWN_POWEROFF.0)
        );
        assert_eq!(
            PowerAction::Restart.shutdown_flags(),
            Some(SHUTDOWN_RESTART.0)
        );
    }

    #[test]
    fn the_flatpak_reaches_every_system_bus_name_nightjar_calls() {
        let manifest =
            include_str!("../packaging/linux/flatpak/io.github.ramazankara.nightjar.yml.in");
        for name in [
            "org.freedesktop.login1",
            "org.freedesktop.NetworkManager",
            "org.freedesktop.RealtimeKit1",
        ] {
            assert!(
                manifest
                    .lines()
                    .any(|l| l.trim() == format!("- --system-talk-name={name}")),
                "{name}"
            );
        }
        assert!(
            !manifest.contains("--socket=system-bus"),
            "only the names Nightjar calls"
        );
    }

    #[test]
    fn the_flatpak_exposes_steam_input_and_host_gamescope_wsi_safely() {
        let manifest =
            include_str!("../packaging/linux/flatpak/io.github.ramazankara.nightjar.yml.in");
        for arg in [
            "- --device=all",
            "- --filesystem=xdg-data/Steam/config/virtualgamepadinfo.txt:ro",
            // What steam_layout.rs needs, and nothing else of Steam's.
            "- --filesystem=~/.steam:ro",
            "- --filesystem=xdg-data/Steam/logs:ro",
            "- --filesystem=xdg-data/Steam/controller_base:ro",
            "- --filesystem=xdg-data/Steam/steamapps/common/Steam Controller Configs:ro",
            "- --filesystem=xdg-data/Steam/steamapps/workshop/content/241100:ro",
            "- --filesystem=xdg-run/gamescope-0",
            "- --filesystem=xdg-run/nightjar-gr10-vrr:create",
            "- --filesystem=host-os:ro",
        ] {
            assert!(
                manifest.lines().any(|l| l.trim() == arg),
                "missing Flatpak permission: {arg}"
            );
        }
        // Exporting xdg-run/gamescope-stats aborts bwrap on stale SteamOS symlinks.
        assert!(
            !manifest.lines().any(|l| l
                .trim()
                .starts_with("- --filesystem=xdg-run/gamescope-stats")),
            "Flatpak must not export xdg-run/gamescope-stats"
        );
        // Host Gamescope WSI manifest must parse cleanly and point at the host layer library.
        let layer: serde_json::Value = serde_json::from_str(include_str!(
            "../packaging/linux/flatpak/VkLayer_FROG_gamescope_wsi.x86_64.json"
        ))
        .expect("valid Gamescope WSI Vulkan layer JSON");
        assert_eq!(
            layer["layer"]["library_path"],
            "/var/run/host/usr/lib/libVkLayer_FROG_gamescope_wsi_x86_64.so"
        );
        assert_eq!(
            layer["layer"]["enable_environment"]["ENABLE_GAMESCOPE_WSI"],
            "1"
        );
        assert_eq!(
            layer["layer"]["disable_environment"]["DISABLE_GAMESCOPE_WSI"],
            "1"
        );
        let launcher = include_str!("../packaging/linux/flatpak/nightjar-gamescope-launcher.sh");
        assert!(launcher.contains("VK_ADD_IMPLICIT_LAYER_PATH"));
        assert!(launcher.contains("NIGHTJAR_FLATPAK_SAVED_PRELOAD"));
        assert!(launcher.contains("probe-gamescope-wsi"));
        assert_eq!(crate::startup::decode_saved_flatpak_preload(None), None);
        assert_eq!(
            crate::startup::decode_saved_flatpak_preload(Some("")),
            Some(None)
        );
        assert_eq!(
            crate::startup::decode_saved_flatpak_preload(Some("x/usr/lib/libfoo.so")),
            Some(Some("/usr/lib/libfoo.so"))
        );
        assert_eq!(
            crate::startup::decode_saved_flatpak_preload(Some("x")),
            Some(Some(""))
        );
        assert_eq!(
            crate::startup::decode_saved_flatpak_preload(Some("bad")),
            None
        );
    }

    #[test]
    fn logind_errors_say_what_happened_in_plain_words() {
        assert!(logind_error_text("TimedOut", true).contains("did not answer"));
        assert!(logind_error_text("TimedOut", true).contains("Nothing was done"));
        // The two real zbus shapes: a D-Bus TimedOut reply and a method-timeout expiry.
        let timed_out_reply =
            logind_error_text("org.freedesktop.DBus.Error.TimedOut: no details", true);
        assert!(timed_out_reply.contains("did not answer"));
        assert!(logind_error_text("I/O error: timed out", false).contains("did not answer"));
        assert!(
            logind_error_text("TimedOut", true).contains("(TimedOut)"),
            "raw text after the plain words"
        );
        assert!(
            logind_error_text("org.freedesktop.DBus.Error.AccessDenied", false).contains("refused")
        );
        assert!(
            logind_error_text("The name org.freedesktop.login1 was not provided", false)
                .contains("not available")
        );
        assert!(logind_error_text("ServiceUnknown", false).contains("not available"));
        assert!(
            logind_error_text("something odd", false).contains("something odd"),
            "unknown errors keep their text"
        );
    }

    #[test]
    fn each_action_has_its_own_words() {
        for action in PowerAction::ALL {
            let others = PowerAction::ALL.into_iter().filter(|a| *a != action);
            for other in others {
                assert_ne!(action.label(), other.label());
                assert_ne!(action.question(), other.question());
                assert_ne!(action.failed(), other.failed());
            }
        }
    }
}
