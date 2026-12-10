//! USB devices through libusb, as the desktop client's USB forwarding serves them to the PC
//! ([`libusb`], with its isochronous transfers in [`iso`]), and the macOS helper that takes a
//! device from one of macOS's own drivers as root ([`helper`]).
//!
//! This is a crate of its own, apart from `nightjar-desktop-media`, for the helper's sake: it is
//! installed outside Nightjar's bundle and runs as root, so it links none of the bundle's media
//! libraries and no more of Nightjar than serving one device takes.

#[cfg(target_os = "macos")]
pub mod helper;
pub mod iso;
pub mod libusb;

/// Linux's name for the device at `ports` on `bus`: `1-2.4`.
pub fn busid(bus: u8, ports: &[u8]) -> String {
    let ports: Vec<String> = ports.iter().map(u8::to_string).collect();
    format!("{bus}-{}", ports.join("."))
}

/// The device at `busid` among `devices`, if it still is the `vid:pid` the user picked.
pub fn plugged_in(devices: &rusb::DeviceList<rusb::Context>, at: &str, vid: u16, pid: u16) -> Option<rusb::Device<rusb::Context>> {
    devices.iter().find(|d| busid(d.bus_number(), &d.port_numbers().unwrap_or_default()) == at
        && d.device_descriptor().is_ok_and(|desc| (desc.vendor_id(), desc.product_id()) == (vid, pid)))
}
