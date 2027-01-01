//! OS-specific Steam Controller (2026) HID backends: cross-platform `SDL_hid_*` (Windows and
//! macOS) and native Linux `/sys/class/hidraw` + `/dev/hidraw*`, which reads a node's usage page
//! from its report descriptor.

use std::ffi::{CStr, CString};

#[cfg(any(target_os = "linux", test))]
use nightjar_policy::sc26_hid::HID_VENDOR_USAGE_PAGE;
use nightjar_policy::sc26_hid::VALVE_VENDOR_ID;
#[cfg(target_os = "linux")]
use nightjar_policy::sc26_hid::{SC26_USB_PRODUCT_ID, is_sc26};
use sdl3_sys::everything::*;

use crate::usb_arbitration;

use super::hid::{HidBackend, HidDevice, HidDeviceInfo, collect_sc26_candidate};

#[cfg_attr(target_os = "linux", allow(dead_code))]
struct SdlHidDevice(*mut SDL_hid_device);

// SAFETY: Each `SdlHidDevice` is exclusively owned by `Sc26Controller` and closed once on drop.
unsafe impl Send for SdlHidDevice {}

impl HidDevice for SdlHidDevice {
    fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        // SAFETY: `self.0` is an open `SDL_hid_device`; `buf` is valid for `buf.len()` bytes.
        let n = unsafe { SDL_hid_read_timeout(self.0, buf.as_mut_ptr(), buf.len(), timeout_ms) };
        if n < 0 {
            Err(crate::sdl::error())
        } else {
            Ok(n as usize)
        }
    }

    fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
        // SAFETY: `self.0` is an open `SDL_hid_device`; `report` is valid for `report.len()`.
        let n = unsafe { SDL_hid_write(self.0, report.as_ptr(), report.len()) };
        if n < 0 {
            Err(crate::sdl::error())
        } else {
            Ok(n as usize)
        }
    }

    fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
        // SAFETY: `self.0` is an open `SDL_hid_device`; `report` is valid for `report.len()`.
        let n = unsafe { SDL_hid_send_feature_report(self.0, report.as_ptr(), report.len()) };
        if n < 0 {
            Err(crate::sdl::error())
        } else {
            Ok(n as usize)
        }
    }

    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        // SAFETY: `self.0` is an open `SDL_hid_device`; `buf` is valid for `buf.len()`.
        let n = unsafe { SDL_hid_get_feature_report(self.0, buf.as_mut_ptr(), buf.len()) };
        if n < 0 {
            Err(crate::sdl::error())
        } else {
            Ok(n as usize)
        }
    }
}

impl Drop for SdlHidDevice {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by `SDL_hid_open_path` and is closed once.
        unsafe { SDL_hid_close(self.0) };
    }
}

/// Production HID backend using SDL3's cross-platform `SDL_hid_*` API (Windows and macOS).
/// Synchronizes enumeration and open calls against main-thread `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)`
/// via `direct_motion::try_enter_gamepad_subsystem`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
#[derive(Default)]
pub struct SdlHidBackend(std::sync::atomic::AtomicBool);

impl HidBackend for SdlHidBackend {
    fn filter_host_controllers(&self, local: bool) {
        self.0.store(local, std::sync::atomic::Ordering::Release);
    }

    fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
        if cfg!(any(target_os = "ios", target_os = "tvos")) {
            return Vec::new();
        }
        let Some(_guard) = crate::stream::direct_motion::try_enter_gamepad_subsystem() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        // SAFETY: `SDL_hid_enumerate` returns a linked list freed by `SDL_hid_free_enumeration`,
        // guarded against concurrent `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)`.
        unsafe {
            let head = SDL_hid_enumerate(VALVE_VENDOR_ID, 0);
            let mut cur = head;
            while !cur.is_null() {
                let info = &*cur;
                collect_sc26_candidate(
                    &mut found,
                    info.vendor_id,
                    info.product_id,
                    info.usage_page,
                    info.interface_number,
                    || {
                        (!info.path.is_null())
                            .then(|| CStr::from_ptr(info.path).to_string_lossy().into_owned())
                    },
                    usb_arbitration::busid_of_path,
                );
                cur = info.next;
            }
            if !head.is_null() {
                SDL_hid_free_enumeration(head);
            }
        }
        if self.0.load(std::sync::atomic::Ordering::Acquire) {
            found.retain(|d| !crate::gamepad::local_outputs::host_path(&d.path));
        }
        found
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String> {
        let Some(_guard) = crate::stream::direct_motion::try_enter_gamepad_subsystem() else {
            return Err("SDL gamepad subsystem suspended".to_owned());
        };
        // IOHIDDeviceOpen can itself prompt. Wait for consent in the launcher, including
        // when the first eligible device appears during a stream.
        #[cfg(target_os = "macos")]
        if self.input_monitoring_missing() {
            return Err("Steam Controller needs Input Monitoring".to_owned());
        }
        let c_path = CString::new(path).map_err(|_| "HID path contains NUL byte".to_owned())?;
        // SAFETY: `c_path` is a valid NUL-terminated C string, guarded against subsystem teardown.
        let handle = unsafe { SDL_hid_open_path(c_path.as_ptr()) };
        if handle.is_null() {
            Err(crate::sdl::error())
        } else {
            Ok(Box::new(SdlHidDevice(handle)))
        }
    }
}

/// Parses `HID_ID=BBBB:VVVVVVVV:PPPPPPPP` from a Linux `/sys/class/hidraw/*/device/uevent` file
/// into `(vid, pid)`.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn parse_hid_id_uevent(uevent: &str) -> Option<(u16, u16)> {
    let line = uevent.lines().find_map(|l| l.strip_prefix("HID_ID="))?;
    let mut parts = line.trim().split(':');
    let _bus = parts.next()?;
    let vid = u32::from_str_radix(parts.next()?, 16).ok()?;
    let pid = u32::from_str_radix(parts.next()?, 16).ok()?;
    Some((vid as u16, pid as u16))
}

/// Parses Linux sysfs `bInterfaceNumber` (hex digits, e.g. `"02\n"`) into a signed interface index.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn parse_hex_interface(text: &str) -> Option<i32> {
    i32::from_str_radix(text.trim(), 16).ok()
}

/// Returns whether a HID report descriptor has a top-level collection on the vendor usage page
/// `0xFF00`, the one the controller's own reports belong to. The controller on its cable has one
/// USB interface whose descriptor lists a mouse, a keyboard and that vendor collection.
///
/// Reads HID short items only as far as needed: the Usage Page in effect (with Push and Pop), the
/// first Usage before a Collection (four bytes carry their own page) and how deep the collections
/// nest. A descriptor that ends in the middle of an item counts up to there.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn report_descriptor_has_vendor_collection(descriptor: &[u8]) -> bool {
    const LONG_ITEM: u8 = 0xFE;
    const USAGE_PAGE: u8 = 0x04;
    const USAGE: u8 = 0x08;
    const COLLECTION: u8 = 0xA0;
    const END_COLLECTION: u8 = 0xC0;
    const PUSH: u8 = 0xA4;
    const POP: u8 = 0xB4;

    let mut usage_page = 0u32;
    let mut pushed_pages: Vec<u32> = Vec::new();
    // A short Usage takes the page in effect when the Usage appears.
    let mut first_usage = None;
    let mut depth = 0u32;
    let mut at = 0usize;
    while let Some(&prefix) = descriptor.get(at) {
        if prefix == LONG_ITEM {
            let Some(&size) = descriptor.get(at + 1) else {
                break;
            };
            at += 3 + usize::from(size);
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => usize::from(n),
        };
        let Some(data) = descriptor.get(at + 1..at + 1 + size) else {
            break;
        };
        let value = data
            .iter()
            .rev()
            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte));
        match prefix & 0xFC {
            USAGE_PAGE => usage_page = value,
            PUSH => pushed_pages.push(usage_page),
            POP => usage_page = pushed_pages.pop().unwrap_or(usage_page),
            USAGE if first_usage.is_none() => {
                first_usage = Some(if size == 4 { value >> 16 } else { usage_page });
            }
            COLLECTION => {
                let page = first_usage.unwrap_or(usage_page);
                if depth == 0 && page == u32::from(HID_VENDOR_USAGE_PAGE) {
                    return true;
                }
                depth += 1;
            }
            END_COLLECTION => depth = depth.saturating_sub(1),
            _ => {}
        }
        if prefix & 0x0C == 0 {
            // A main item uses up the usages named before it.
            first_usage = None;
        }
        at += 1 + size;
    }
    false
}

/// A wired interface without a readable descriptor can fall back to its number. A
/// readable keyboard or mouse descriptor is evidence against claiming that interface.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_hidraw_usage_page(report_descriptor: Option<&[u8]>) -> Option<u16> {
    match report_descriptor {
        None | Some([]) => Some(0),
        Some(descriptor) => {
            report_descriptor_has_vendor_collection(descriptor).then_some(HID_VENDOR_USAGE_PAGE)
        }
    }
}

/// Encodes Linux `HIDIOCSFEATURE(len)` (`_IOC(_IOC_WRITE|_IOC_READ, 'H', 0x06, len)`).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) const fn linux_hidiocsfeature(len: usize) -> u32 {
    0xC000_4806_u32 | (((len as u32) & 0x3FFF) << 16)
}

/// Encodes Linux `HIDIOCGFEATURE(len)` (`_IOC(_IOC_WRITE|_IOC_READ, 'H', 0x07, len)`).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) const fn linux_hidiocgfeature(len: usize) -> u32 {
    0xC000_4807_u32 | (((len as u32) & 0x3FFF) << 16)
}

/// Native Linux `/sys/class/hidraw` + `/dev/hidraw*` backend avoiding off-thread `SDL_hid_*`
/// (`libusb` `usb_string_cache` heap corruption on SteamOS Desktop Mode, nightjar#251).
#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct LinuxHidrawBackend(std::sync::atomic::AtomicBool);

#[cfg(target_os = "linux")]
struct LinuxHidrawDevice(libc::c_int);

#[cfg(target_os = "linux")]
impl Drop for LinuxHidrawDevice {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned file descriptor opened by `LinuxHidrawBackend::open`.
        unsafe { libc::close(self.0) };
    }
}

#[cfg(target_os = "linux")]
impl HidDevice for LinuxHidrawDevice {
    fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        let mut pfd = libc::pollfd {
            fd: self.0,
            events: libc::POLLIN,
            revents: 0,
        };
        let poll_rc = loop {
            // SAFETY: valid `pollfd` pointer and count 1.
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(format!("hidraw poll failed: {err}"));
            }
            break rc;
        };
        if poll_rc == 0 {
            return Ok(0);
        }
        if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
            && pfd.revents & libc::POLLIN == 0
        {
            return Err("hidraw device disconnected".to_owned());
        }
        loop {
            // SAFETY: `self.0` is open and `buf` is writable for `buf.len()` bytes.
            let n = unsafe { libc::read(self.0, buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EINTR) => continue,
                    Some(libc::EAGAIN) => return Ok(0),
                    _ => return Err(format!("hidraw read failed: {err}")),
                }
            }
            return Ok(n as usize);
        }
    }

    fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
        loop {
            // SAFETY: `self.0` is open and `report` is readable for `report.len()` bytes.
            let n = unsafe { libc::write(self.0, report.as_ptr().cast(), report.len()) };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(format!("hidraw write failed: {err}"));
            }
            return Ok(n as usize);
        }
    }

    fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
        let req = linux_hidiocsfeature(report.len()) as libc::Ioctl;
        loop {
            // SAFETY: `self.0` is an open hidraw fd; kernel reads `report.len()` bytes.
            let n = unsafe { libc::ioctl(self.0, req, report.as_ptr()) };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(format!("HIDIOCSFEATURE failed: {err}"));
            }
            return Ok(n as usize);
        }
    }

    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let req = linux_hidiocgfeature(buf.len()) as libc::Ioctl;
        loop {
            // SAFETY: `self.0` is an open hidraw fd; kernel writes up to `buf.len()` bytes.
            let n = unsafe { libc::ioctl(self.0, req, buf.as_mut_ptr()) };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(format!("HIDIOCGFEATURE failed: {err}"));
            }
            return Ok(n as usize);
        }
    }
}

#[cfg(target_os = "linux")]
impl HidBackend for LinuxHidrawBackend {
    fn filter_host_controllers(&self, local: bool) {
        self.0.store(local, std::sync::atomic::Ordering::Release);
    }

    fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
        let Ok(entries) = std::fs::read_dir("/sys/class/hidraw") else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name.starts_with("hidraw"))
            .collect();
        names.sort_by(|a, b| {
            let num = |s: &str| s.strip_prefix("hidraw").and_then(|n| n.parse::<u32>().ok());
            (num(a).unwrap_or(u32::MAX), a).cmp(&(num(b).unwrap_or(u32::MAX), b))
        });
        let mut found = Vec::new();
        for name in names {
            let sys_dev = std::path::PathBuf::from("/sys/class/hidraw")
                .join(&name)
                .join("device");
            let Ok(uevent) = std::fs::read_to_string(sys_dev.join("uevent")) else {
                continue;
            };
            let Some((vid, pid)) = parse_hid_id_uevent(&uevent) else {
                continue;
            };
            if !is_sc26(vid, pid) {
                continue;
            }
            let interface_number =
                std::fs::read_to_string(sys_dev.join("..").join("bInterfaceNumber"))
                    .ok()
                    .and_then(|s| parse_hex_interface(&s))
                    .unwrap_or(-1);
            // Only a wired controller needs the new single-interface fallback.
            // Keep the puck's boot interfaces and Bluetooth enumeration unchanged.
            let usage_page = if pid == SC26_USB_PRODUCT_ID && interface_number <= 0 {
                let descriptor = std::fs::read(sys_dev.join("report_descriptor")).ok();
                let Some(page) = linux_hidraw_usage_page(descriptor.as_deref()) else {
                    continue;
                };
                page
            } else {
                0
            };
            collect_sc26_candidate(
                &mut found,
                vid,
                pid,
                usage_page,
                interface_number,
                || Some(format!("/dev/{name}")),
                usb_arbitration::busid_of_path,
            );
        }
        if self.0.load(std::sync::atomic::Ordering::Acquire) {
            found.retain(|d| !crate::gamepad::local_outputs::host_path(&d.path));
        }
        found
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String> {
        let c_path = CString::new(path).map_err(|_| "HID path contains NUL byte".to_owned())?;
        // SAFETY: `c_path` is a valid NUL-terminated path string.
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            Err(format!(
                "hidraw open {path} failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(Box::new(LinuxHidrawDevice(fd)))
        }
    }
}
