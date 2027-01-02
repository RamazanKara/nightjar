//! Keep the host's controllers out of its own client. SDL gives every attachment a
//! new instance ID, even if Windows reuses an XInput player number. Remember those
//! IDs until removal so queued presses cannot drive the launcher or Control Center.

use super::{Gamepads, is_steam_virtual_gamepad_id};
use sdl3_sys::everything::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::Checks;

impl Gamepads {
    pub(crate) fn remember_output(&mut self, id: SDL_JoystickID) {
        if !self.local_outputs.contains(&id) {
            self.local_outputs.push(id);
        }
    }

    pub(super) fn skip_output(&mut self, id: SDL_JoystickID) -> bool {
        if !self.local_outputs.contains(&id) && !is_steam_virtual_gamepad_id(id) {
            // SAFETY: read-only SDL query by instance id. Copy before any other SDL call.
            let path = unsafe { SDL_GetGamepadPathForID(id) };
            if !path.is_null() {
                let path = unsafe { std::ffi::CStr::from_ptr(path) }.to_string_lossy();
                if host_path(&path) {
                    self.remember_output(id);
                } else {
                    #[cfg(windows)]
                    self.output_checks.start(id, &path);
                }
            }
        }
        self.filter_outputs && self.local_outputs.contains(&id)
    }

    /// SDL's PS5 driver replaces the USB serial with feature report 9's reversed
    /// address. Both identify the host's USB/IP pad, including on macOS where
    /// GameController need not expose a PnP path.
    pub(super) fn skip_serial(&mut self, id: SDL_JoystickID, pad: *mut SDL_Gamepad) -> bool {
        // SAFETY: open gamepad. SDL owns the serial.
        unsafe {
            let ptr = SDL_GetGamepadSerial(pad);
            if !ptr.is_null() && host_serial(&std::ffi::CStr::from_ptr(ptr).to_string_lossy()) {
                self.remember_output(id);
                return self.filter_outputs;
            }
        }
        false
    }

    /// The SDL filter already counted this as undelivered. Consume it
    /// on the side that queued it, even when no playing pad was opened.
    pub fn consume_output_event(
        &self,
        event: &SDL_Event,
        other: Option<&Self>,
        dispatched: impl FnOnce(&SDL_Event),
    ) -> bool {
        if self.suppresses_output_event(event)
            || other.is_some_and(|pads| pads.suppresses_output_event(event))
        {
            // In a split one side can be this PC and the other a relay.
            // A pad in use by the remote side still belongs to it.
            // SAFETY: suppression matched a joystick or gamepad event.
            let id = unsafe { event.gdevice.which };
            if other.is_some_and(|pads| self.pads.iter().chain(&pads.pads).any(|p| p.id == id)) {
                return false;
            }
            dispatched(event);
            return true;
        }
        false
    }

    pub(super) fn suppresses_output_event(&self, event: &SDL_Event) -> bool {
        if !self.filter_outputs || self.local_outputs.is_empty() {
            return false;
        }
        // SAFETY: all joystick/gamepad events start with the same instance id.
        // Leave arrival and removal to the regular path, including split screen.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            (SDL_EVENT_JOYSTICK_AXIS_MOTION.0..=SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED.0)
                .contains(&kind.0)
                && !matches!(kind, SDL_EVENT_GAMEPAD_REMOVED | SDL_EVENT_GAMEPAD_ADDED)
                && self.local_outputs.contains(&event.gdevice.which)
        }
    }

    /// SDL can announce a pad before the host learns its XInput slot.
    /// Reconcile late answers on the window thread, outside the input lock.
    #[cfg(windows)]
    pub(super) fn poll_outputs(&mut self, mut removed: impl FnMut(&Self, u8)) {
        if self.output_checks.ready(&mut self.local_outputs) && self.filter_outputs {
            self.close_outputs(&mut removed);
        }
    }

    fn close_outputs(&mut self, mut removed: impl FnMut(&Self, u8)) {
        for id in self.local_outputs.clone() {
            if let Some(slot) = self.removed(id) {
                removed(self, slot);
            }
            self.remember_output(id);
        }
    }

    pub fn check_host_controllers(&mut self) {
        if !self.filter_outputs {
            return;
        }
        #[cfg(windows)]
        self.output_checks.ready(&mut self.local_outputs);
        let open: Vec<_> = self.pads.iter().map(|pad| pad.id).collect();
        for id in open {
            self.skip_output(id);
        }
        self.close_outputs(|_, _| {});
    }

    /// Avoid looking up a route on every frame of the same host's menu.
    pub fn launcher_host(&mut self, host: Option<std::net::SocketAddr>) {
        if self.launcher_target.map(|(ip, _)| ip) != host {
            self.launcher_target = host.map(|ip| (ip, crate::network::this_pc(ip)));
        }
        let local = self.launcher_target.is_some_and(|(_, local)| local);
        if local != self.filter_outputs {
            self.filter_host_controllers(local);
        }
    }

    /// The launcher with no selected host and a stream to another PC
    /// both accept the controllers of a parent stream.
    pub fn filter_host_controllers(&mut self, local: bool) {
        if self.filter_outputs != local {
            self.filter_outputs = local;
            self.sc26.filter_host_controllers(local);
            self.sc26_rescan = true;
            if !local {
                for id in self.local_outputs.clone() {
                    let _ = self.added(id);
                }
            }
        }
        if local {
            self.check_host_controllers();
        }
    }
}

fn host_serial(serial: &str) -> bool {
    let serial = serial.to_ascii_uppercase();
    ["RUBYDS5", "BUTTERPOLLO"].iter().any(|prefix| {
        serial
            .strip_prefix(prefix)
            .is_some_and(|s| s.parse::<u8>().is_ok_and(|n| n < 16 && s == n.to_string()))
    }) || ["02-59-42-55-52-0", "02594255520"].iter().any(|prefix| {
        serial
            .strip_prefix(prefix)
            .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_hexdigit())
    })
}

/// SDL's XInput path has no PnP identity. The driver assigns the light
/// from its own reservation, independently of Windows' player numbers.
/// Only the host's explicit mark can tell us this is one of its pads.
#[cfg(any(windows, test))]
fn windows_path(
    path: &str,
    marked: impl FnOnce(u32) -> bool,
    device: impl FnOnce(&str) -> bool,
) -> bool {
    match super::trigger_motors::player_in(path) {
        Some(n) => n < 4 && marked(n),
        None => device(path),
    }
}

pub(crate) fn host_path(path: &str) -> bool {
    #[cfg(windows)]
    return windows::host_path(path);
    #[cfg(target_os = "linux")]
    return linux_path(path).unwrap_or(false);
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = path;
        false
    }
}

#[cfg(any(target_os = "linux", test))]
fn host_phys(phys: &str) -> bool {
    let Some(slot) = phys.trim().strip_prefix("rubylight/input") else {
        return false;
    };
    let slot = slot.strip_prefix("-early").unwrap_or(slot);
    !slot.is_empty() && slot.bytes().all(|n| n.is_ascii_digit())
}

#[cfg(target_os = "linux")]
fn linux_path(path: &str) -> Option<bool> {
    let name = std::path::Path::new(path).file_name()?.to_str()?;
    let class = if name.starts_with("hidraw") {
        "hidraw"
    } else if name.starts_with("event") || name.starts_with("js") {
        "input"
    } else {
        return None;
    };
    let sys = std::fs::canonicalize(format!("/sys/class/{class}/{name}/device")).ok()?;
    Some(linux_device(&sys, |file| {
        std::fs::read_to_string(file).unwrap_or_default()
    }))
}

#[cfg(target_os = "linux")]
fn linux_device(sys: &std::path::Path, load: impl Fn(std::path::PathBuf) -> String) -> bool {
    for parent in sys
        .ancestors()
        .take_while(|p| p.starts_with("/sys/devices"))
    {
        let read = |file: &str| load(parent.join(file));
        if host_phys(&read("phys"))
            || read("uevent")
                .lines()
                .filter_map(|line| line.strip_prefix("HID_PHYS="))
                .any(host_phys)
            || host_serial(read("serial").trim())
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_outputs_never_use_the_driver_light_as_an_xinput_number() {
        // Two Rubylight pads have lights 0 and 1, wherever Windows put
        // them. Try every ordering with either one or two real pads.
        for count in [3u32, 4] {
            for first in 0..count {
                for second in (0..count).filter(|n| *n != first) {
                    for player in 0..count {
                        let path = format!("XInput#{player}");
                        let ours = [first, second];
                        assert_eq!(
                            windows_path(&path, |n| ours.contains(&n), |_| player < 2),
                            ours.contains(&player),
                            "virtual slots {ours:?}, {path}"
                        );
                        assert!(!windows_path(&path, |_| false, |_| true));
                    }
                }
            }
        }
        assert!(windows_path("HID", |_| false, |p| p == "HID"));
    }

    #[test]
    fn local_outputs_have_specific_physical_paths_and_usb_serials() {
        for s in ["rubylight/input0", "rubylight/input-early12\n"] {
            assert!(host_phys(s));
        }
        for s in [
            "",
            "usb-0000:01:00.0-1/input0",
            "rubylight/input",
            "rubylight/input2/wheel",
        ] {
            assert!(!host_phys(s));
        }
        for s in [
            "RUBYDS50",
            "BUTTERPOLLO15",
            "02-59-42-55-52-0a",
            "025942555200",
            "02594255520f",
        ] {
            assert!(host_serial(s), "expected host serial: {s}");
        }
        for s in [
            "",
            "BUTTERPOLLO",
            "RUBYDS516",
            "02-59-42-55-52-10",
            "02-59-42-55-52-",
            "025942555210",
            "02594255520",
            "0259425552000",
        ] {
            assert!(!host_serial(s), "unexpected host serial: {s}");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn local_outputs_linux_reads_evdev_uhid_and_usbip_ancestors() {
    let input = std::path::Path::new("/sys/devices/usb/hid/input");
    for (attr, value, owned) in [
        ("input/phys", "rubylight/input1\n", true),
        ("input/phys", "usb-0000:01:00.0-1/input0", false),
        ("hid/uevent", "HID_PHYS=rubylight/input-early1\n", true),
        ("usb/serial", "BUTTERPOLLO3\n", true),
        ("usb/serial", "025942555203\n", true),
    ] {
        assert_eq!(
            linux_device(input, |file| if file.ends_with(attr) {
                value.into()
            } else {
                String::new()
            }),
            owned
        );
    }
}
