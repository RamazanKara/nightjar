//! Direct `SDL_hid_*` driver for the physical Steam Controller (2026) over USB (`28de:1302`),
//! Bluetooth LE (`28de:1303`, HID-over-GATT), and wireless receivers (`28de:1304` and `28de:1305`)
//! across Windows, Linux, and macOS.
//!
//! Claims the vendor HID interface (`usage_page == 0xFF00` on Windows/macOS and, read from the
//! report descriptor, on Linux, or else the controller hidraw node by its interface number),
//! reads hardware firmware attributes (`0x5500_0008`), announces
//! `LI_CTYPE_STEAM` with full SC26 capabilities, streams buttons/sticks/triggers/dual-trackpad/
//! motion/battery reports (`0x42`, `0x45`, `0x47`), forwards host `0x5504` (`SteamHaptic`) and
//! `0x5505` (`SteamSettings`, filtering link-owned registers on all connections) directly back to hardware,
//! maintains the BLE lizard/watchdog keep-alive, and yields/resumes cleanly under
//! [`crate::usb_arbitration`].
//!
//! A controller counts as connected from its first state report and is released after three
//! seconds without one, as in `jlobue10/moonlight-qt` (`steamcontrollerlink.cpp`, GPL-3.0) and
//! `jlobue10/moonlight-android` (`SteamControllerUsb.java`, GPL-3.0).
//!
//! Bluetooth LE HID-over-GATT enumeration, `0x45`/`0x47` state handling, keep-alive, and reserved
//! settings filtering follow `jlobue10/moonlight-qt` (`steamcontrollerlink.cpp`, GPL-3.0).
//!
//! Submodules:
//! - [`mapping`]: protocol arrival spec, Moonlight/SDL mapping, synthetic SDL events, and HID
//!   hardware probe/lizard-mode helpers.
//! - [`hid`]: HID device/backend traits, interface filtering/deduplication, and macOS Input
//!   Monitoring failure tracking.
//! - [`backend`]: OS HID backends (`SDL_hid_*` for Windows/macOS and native `/dev/hidraw*` on Linux).
//! - [`controller`]: per-controller state, report decoding, motion pacing, and announcement.
//! - [`worker`]: background `nightjar-sc26` HID worker thread and per-device reader/writer actors.
//! - [`manager`], [`scan`], [`reports`]: [`Sc26Manager`] slot allocation, USB arbitration,
//!   sync/async scanning, report draining/flushing, and host-to-hardware feedback.

use std::time::Duration;

mod backend;
mod controller;
mod hid;
#[cfg(target_os = "macos")]
pub mod input_monitoring;
mod manager;
mod mapping;
mod players;
mod reports;
mod scan;
mod worker;

#[cfg(target_os = "linux")]
pub use backend::LinuxHidrawBackend;
pub use backend::SdlHidBackend;
#[cfg(test)]
pub(crate) use backend::{
    linux_hidiocgfeature, linux_hidiocsfeature, linux_hidraw_usage_page, parse_hex_interface,
    parse_hid_id_uevent, report_descriptor_has_vendor_collection,
};
pub(crate) use controller::Sc26Controller;
pub use controller::{
    Sc26Drained, Sc26MenuCursor, Sc26MenuMouseAction, Sc26PointerEvent, Sc26QueuedEvent,
};
#[cfg(test)]
pub(crate) use hid::is_macos_hid_permission_error;
pub use hid::{
    HidBackend, HidDevice, HidDeviceInfo, is_sc26_hid_ids, is_sc26_hid_interface,
    select_sc26_interfaces,
};
pub use manager::Sc26Manager;
pub use mapping::{SC26_JOYSTICK_ID_BASE, sc26_joystick_id};
pub(crate) use mapping::{
    Sc26ChordState, moonlight_buttons_to_sdl_mask, sc26_arrival_spec, sdl_button_bit_to_moonlight,
    synth_removed_event, with_sdl_buttons,
};

/// How often the manager rescans for hotplugged physical SC26 HID endpoints.
const RESCAN_INTERVAL: Duration = Duration::from_secs(1);
/// How often a Bluetooth LE SC26 link refreshes lizard-off / IMU settings.
const BLE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
/// How long a controller may send no state report before it is released as if unplugged, over
/// every connection. It is announced again with the next one.
const STATE_SILENCE: Duration =
    Duration::from_millis(nightjar_policy::sc26_hid::STATE_SILENCE_TIMEOUT_MS as u64);
/// Upper bound on HID reports drained per tick so a flood never starves the event loop.
const MAX_REPORTS_PER_TICK: usize = 32;
/// Upper bound on buffered worker input reports if the UI/render loop stalls (lifecycle events are
/// never dropped).
const MAX_QUEUED_INPUT_EVENTS: usize = 128;
/// Upper bound on queued haptic output writes so slow links never build an unbounded backlog.
const MAX_QUEUED_HAPTIC_CMDS: usize = 32;
/// Sentinel slot index for an open handle no controller reports on, such as a wireless puck
/// receiver with no linked controller (or an over-capacity controller beyond `MAX_PADS`).
const UNASSIGNED_SLOT: u8 = u8::MAX;

fn macos_input_monitoring_notice() -> String {
    crate::strings::tr(
        "Allow Nightjar in System Settings › Privacy & Security › Input Monitoring, then reopen Nightjar to use your Steam Controller. If it’s already on, remove the entry with − and add this copy with +.",
    )
    .to_owned()
}

/// For test doubles across the crate: `device` as the handle of a controller that is there, with
/// the first of the state reports its firmware sends all the time waiting to be read. On a handle
/// without one no controller counts as connected.
#[cfg(test)]
pub(crate) fn reporting_for_test(device: impl HidDevice) -> Box<dyn HidDevice> {
    use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE};

    struct Reporting<D>(D, bool);
    impl<D: HidDevice> HidDevice for Reporting<D> {
        fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
            if std::mem::replace(&mut self.1, true) {
                return self.0.read_timeout(buf, timeout_ms);
            }
            // The state report of a controller nobody touches.
            let len = INPUT_REPORT_SIZE.min(buf.len());
            buf[..len].fill(0);
            buf[0] = INPUT_REPORT_ID;
            Ok(len)
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            self.0.write_output(report)
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            self.0.send_feature_report(report)
        }
        fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
            self.0.get_feature_report(buf)
        }
    }
    Box::new(Reporting(device, false))
}

#[cfg(test)]
mod tests;
