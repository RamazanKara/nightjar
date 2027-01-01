//! Match an SDL path to the device that owns it. A physical Xbox controller
//! and the virtual one have the same VID, PID and revision by design.

use super::host_serial;
use crate::usb_arbitration::windows_instance_id_from_device_path;
use windows::{
    Win32::Devices::DeviceAndDriverInstallation::*,
    core::{GUID, PCWSTR},
};

mod game_input;

const XUSB: GUID = GUID::from_u128(0xec87f1e3_c13b_4100_b5f7_8b84d54260cb);
const HID: GUID = GUID::from_u128(0x4d1e55b2_f16f_11cf_88cb_001111000030);

use sdl3_sys::everything::SDL_JoystickID;
use std::time::{Duration, Instant};

pub(super) fn host_path(path: &str) -> bool {
    super::windows_path(path, marked, owned)
}

/// The host learns its XInput slot on its next poll. GameInput needs
/// device enumeration and a DLL load, both on a worker. An unconfirmed
/// pad remains usable. Never carry an answer across SDL attachments.
#[derive(Default)]
pub(in crate::gamepad) struct Checks(Vec<(SDL_JoystickID, Check)>);

enum Check {
    Slot {
        player: u32,
        next: Instant,
        until: Instant,
    },
    Device(std::thread::JoinHandle<bool>),
}

impl Checks {
    pub(super) fn start(&mut self, pad: SDL_JoystickID, path: &str) {
        if self.0.iter().any(|(id, _)| *id == pad) {
            return;
        }
        let check = if let Some(player) =
            super::super::trigger_motors::player_in(path).filter(|n| *n < 4)
        {
            let now = Instant::now();
            Check::Slot {
                player,
                next: now + Duration::from_millis(25),
                until: now + Duration::from_secs(2),
            }
        } else if let Some(id) = game_input::device_id(path) {
            let Ok(worker) = std::thread::Builder::new()
                .name("nightjar-gameinput".into())
                .spawn(move || {
                    interfaces(&XUSB)
                        .chain(interfaces(&HID))
                        .any(|p| owned(&p) && game_input::matches(&p, id))
                })
            else {
                return;
            };
            Check::Device(worker)
        } else {
            return;
        };
        self.0.push((pad, check));
    }

    pub(in crate::gamepad) fn forget(&mut self, pad: SDL_JoystickID) {
        self.0.retain(|(id, _)| *id != pad);
    }

    pub(super) fn ready(&mut self, outputs: &mut Vec<SDL_JoystickID>) -> bool {
        if self.0.is_empty() {
            return false;
        }
        self.collect(outputs, Instant::now(), marked)
    }

    fn collect(
        &mut self,
        outputs: &mut Vec<SDL_JoystickID>,
        now: Instant,
        marked: impl Fn(u32) -> bool,
    ) -> bool {
        let before = outputs.len();
        for index in (0..self.0.len()).rev() {
            match &mut self.0[index].1 {
                Check::Slot {
                    player,
                    next,
                    until,
                } => {
                    if now < *next {
                        continue;
                    }
                    if !marked(*player) {
                        if now < *until {
                            *next = now + Duration::from_millis(100);
                        } else {
                            self.0.swap_remove(index);
                        }
                        continue;
                    }
                }
                Check::Device(worker) if !worker.is_finished() => continue,
                Check::Device(_) => {}
            }
            let (pad, check) = self.0.swap_remove(index);
            if let Check::Device(worker) = check
                && !worker.join().unwrap_or(false)
            {
                continue;
            }
            if !outputs.contains(&pad) {
                outputs.push(pad);
            }
        }
        outputs.len() != before
    }
}

/// The co-op host observes the exact slot at plug time, also for a driver
/// without a working player light. A service's event may deny us access.
fn marked(player: u32) -> bool {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE},
    };
    let name: Vec<_> = format!(r"Global\Rubylight.Coop.XInput.{player}")
        .encode_utf16()
        .chain([0])
        .collect();
    // Windows can deny a zero-access open even to the creator. Request
    // only the right to wait, and never infer identity from a denial.
    // SAFETY: terminated name. Release the handle immediately.
    unsafe {
        match OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) {
            Ok(event) => {
                let _ = CloseHandle(event);
                true
            }
            Err(_) => false,
        }
    }
}

fn interfaces(class: &GUID) -> impl Iterator<Item = String> {
    let mut size = 0;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    // SAFETY: null selects every device. The size is in UTF-16 code units.
    let mut names = unsafe {
        if CM_Get_Device_Interface_List_SizeW(&mut size, class, PCWSTR::null(), flags) == CR_SUCCESS
        {
            vec![0; size as usize]
        } else {
            Vec::new()
        }
    };
    // SAFETY: the slice supplies its own length, including both terminators.
    if !names.is_empty()
        && unsafe { CM_Get_Device_Interface_ListW(class, PCWSTR::null(), &mut names, flags) }
            != CR_SUCCESS
    {
        names.clear();
    }
    names
        .split(|&v| v == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect::<Vec<_>>()
        .into_iter()
}

fn hardware_id(id: &str) -> bool {
    id.eq_ignore_ascii_case(r"Root\RubylightVirtualGamepad")
        || id.eq_ignore_ascii_case(r"Rubylight\XInputPad")
}

fn owned(path: &str) -> bool {
    let Some(instance) = windows_instance_id_from_device_path(path) else {
        return false;
    };
    let wide: Vec<_> = instance.encode_utf16().chain([0]).collect();
    let mut node = 0;
    // SAFETY: the instance string is terminated. CfgMgr32 supplies each node and
    // writes at most the buffer size given in characters (ID) or bytes (MULTI_SZ).
    unsafe {
        if CM_Locate_DevNodeW(&mut node, PCWSTR(wide.as_ptr()), CM_LOCATE_DEVNODE_NORMAL)
            != CR_SUCCESS
        {
            return false;
        }
        for _ in 0..16 {
            let mut ids = [0u16; 1024];
            let mut bytes = size_of_val(&ids) as u32;
            if CM_Get_DevNode_Registry_PropertyW(
                node,
                CM_DRP_HARDWAREID,
                None,
                Some(ids.as_mut_ptr().cast()),
                &mut bytes,
                0,
            ) == CR_SUCCESS
                && ids
                    .split(|&u| u == 0)
                    .take_while(|id| !id.is_empty())
                    .any(|id| hardware_id(&String::from_utf16_lossy(id)))
            {
                return true;
            }
            if CM_Get_Device_IDW(node, &mut ids, 0) == CR_SUCCESS {
                let end = ids.iter().position(|&v| v == 0).unwrap_or(ids.len());
                let name = String::from_utf16_lossy(&ids[..end]);
                if name
                    .rsplit_once('\\')
                    .is_some_and(|(_, serial)| host_serial(serial))
                {
                    return true;
                }
            }
            let child = node;
            if CM_Get_Parent(&mut node, child, 0) != CR_SUCCESS {
                break;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_outputs_handle_a_late_mark_without_hiding_a_reused_slot() {
        let mut checks = Checks::default();
        let mut outputs = Vec::new();
        let gone = SDL_JoystickID(19);
        let late = SDL_JoystickID(20);
        checks.start(gone, "XInput#2");
        checks.start(late, "XInput#1");
        checks.forget(gone);
        let now = Instant::now() + Duration::from_millis(30);
        assert!(!checks.collect(&mut outputs, now, |_| false));
        assert!(checks.collect(&mut outputs, now + Duration::from_secs(1), |_| true));
        assert!(outputs == [late]);
        assert!(!checks.collect(&mut outputs, now + Duration::from_secs(2), |_| true));
    }

    #[test]
    fn local_outputs_follow_the_lifetime_of_a_coop_marker() {
        use windows::Win32::{Foundation::CloseHandle, System::Threading::CreateEventW};
        // Outside XInput's range so no real controller can be affected.
        let number = std::process::id() + 4;
        let name: Vec<_> = format!(r"Global\Rubylight.Coop.XInput.{number}")
            .encode_utf16()
            .chain([0])
            .collect();
        assert!(!marked(number));
        // SAFETY: sole owner of the handle, name is terminated.
        unsafe {
            let event = CreateEventW(None, true, false, PCWSTR(name.as_ptr())).unwrap();
            assert!(marked(number));
            CloseHandle(event).unwrap();
        }
        assert!(!marked(number));
    }

    #[test]
    fn local_outputs_are_recognized_by_driver_not_model() {
        assert!(hardware_id(r"ROOT\RUBYLIGHTVIRTUALGAMEPAD"));
        assert!(hardware_id(r"Rubylight\XInputPad"));
        assert!(!hardware_id(r"HID\VID_045E&PID_028E"));
        assert!(!hardware_id(r"ROOT\ViGEmBus"));
        assert!(!hardware_id(r"ROOT\RubylightVirtualGamepadOther"));
    }
}
