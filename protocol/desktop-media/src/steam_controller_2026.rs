//! Direct `SDL_hid_*` driver for the physical Steam Controller (2026) over USB (`28de:1302`),
//! Bluetooth LE (`28de:1303`, HID-over-GATT), and its wireless puck (`28de:1304`) across Windows,
//! Linux, and macOS.
//!
//! Claims the vendor HID interface (`usage_page == 0xFF00` on Windows/macOS, or the controller
//! hidraw node on Linux), reads hardware firmware attributes (`0x5500_0008`), announces
//! `LI_CTYPE_STEAM` with full SC26 capabilities, streams buttons/sticks/triggers/dual-trackpad/
//! motion/battery reports (`0x42`, `0x45`, `0x47`), forwards host `0x5504` (`SteamHaptic`) and
//! `0x5505` (`SteamSettings`, filtering link-owned registers on BLE) directly back to hardware,
//! maintains the BLE lizard/watchdog keep-alive, and yields/resumes cleanly under
//! [`crate::usb_arbitration`].
//!
//! Bluetooth LE HID-over-GATT enumeration, `0x45`/`0x47` state handling, keep-alive, and reserved
//! settings filtering follow `jlobue10/moonlight-qt` (`steamcontrollerlink.cpp`, GPL-3.0).

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::motion_type;
use nightjar_policy::sc26_hid::{
    self, AttributesBuilder, BATTERY_REPORT_ID, BATTERY_REPORT_SIZE, CMD_GET_ATTRIBUTES_VALUES,
    CMD_GET_DEVICE_INFO, CMD_GET_STRING_ATTRIBUTE, FEATURE_REPORT_SIZE, FEATURES_REPORT_ID,
    HID_VENDOR_USAGE_PAGE, InputReport, STRING_ATTR_BOARD_SERIAL, STRING_ATTR_UNIT_SERIAL,
    SUPPORTED_BUTTON_FLAGS, TrackpadTracker, VALVE_VENDOR_ID, WirelessEvent,
};
use rubylight_protocol::steam_controller::{
    LEFT_PAD_CLICK_FLAG, LEFT_TRIGGER_CLICK_FLAG, LI_CCAP_GRIP_SENSE, LI_CCAP_SC26_BUTTONS,
    LI_CCAP_STEAM_ATTRIBUTES, LI_CCAP_STICK_TOUCH, LI_CTYPE_STEAM, RIGHT_PAD_CLICK_FLAG,
    RIGHT_TRIGGER_CLICK_FLAG, STEAM_SETTINGS_LOAD_DEFAULTS, SteamHaptic, SteamSettings,
};
use sdl3_sys::everything::*;

use crate::gamepad::pad::Guide;
use crate::gamepad_types::{
    BUTTON_MAP, CTYPE_PS, CTYPE_UNKNOWN, MAX_PADS, arrival_capabilities_for,
    drops_motion_and_touchpad_for, effective_connect_as, invert,
};
use crate::pads_view::{PadBrand, PadEntry};
use crate::usb_arbitration::{self, PadIdentity, Registry};

/// Resolves `(controller_type, arrival_capabilities, supported_button_flags)` for a physical
/// SC26 under stream-level `forced_ctype` (`0` = default `LI_CTYPE_STEAM`).
pub(crate) fn sc26_arrival_spec(forced_ctype: u8, motion: bool) -> (u8, u16, u32) {
    let kind = effective_connect_as(LI_CTYPE_STEAM, forced_ctype);
    let mut base = sc26_hid::arrival_capabilities(motion);
    if kind != LI_CTYPE_STEAM {
        base &= !(LI_CCAP_STEAM_ATTRIBUTES
            | LI_CCAP_GRIP_SENSE
            | LI_CCAP_STICK_TOUCH
            | LI_CCAP_SC26_BUTTONS);
    }
    let caps = arrival_capabilities_for(sc26_hid::scope_capabilities(kind, base), kind);
    let buttons = if kind == LI_CTYPE_STEAM {
        SUPPORTED_BUTTON_FLAGS
    } else {
        SUPPORTED_BUTTON_FLAGS
            & !(sc26_hid::TOUCH_ONLY_FLAGS
                | LEFT_PAD_CLICK_FLAG
                | RIGHT_PAD_CLICK_FLAG
                | LEFT_TRIGGER_CLICK_FLAG
                | RIGHT_TRIGGER_CLICK_FLAG)
    };
    (kind, caps, buttons)
}

/// Synthetic `SDL_JoystickID` base assigned to directly claimed physical SC26 devices for local
/// UI navigation (`App::navigate`, Control Center, Launch Curtain) and repeat tracking.
pub const SC26_JOYSTICK_ID_BASE: u32 = 0x5C26_0000;

/// Returns the synthetic `SDL_JoystickID` for a physical SC26 in controller slot `index`.
pub const fn sc26_joystick_id(index: u8) -> SDL_JoystickID {
    SDL_JoystickID(SC26_JOYSTICK_ID_BASE | (index as u32))
}

/// Converts Moonlight button flags into SDL `1 << SDL_GamepadButton` bitmask (`0..BUTTON_MAP.len()`).
pub(crate) fn moonlight_buttons_to_sdl_mask(buttons: u32) -> u32 {
    let mut sdl = 0u32;
    for (idx, &flag) in BUTTON_MAP.iter().enumerate() {
        if buttons & flag != 0 {
            sdl |= 1u32 << idx;
        }
    }
    sdl
}

/// Converts a single SDL button mask (`1 << SDL_GamepadButton`) back to its Moonlight button bit.
pub(crate) fn sdl_button_bit_to_moonlight(sdl_bit: u32) -> u32 {
    if sdl_bit == 0 {
        return 0;
    }
    let idx = sdl_bit.trailing_zeros() as usize;
    BUTTON_MAP.get(idx).copied().unwrap_or(0)
}

fn trigger_u8_to_sdl_i16(v: u8) -> i16 {
    ((i32::from(v) * 32767) / 255) as i16
}

fn synth_button_event(which: SDL_JoystickID, button: u8, down: bool) -> SDL_Event {
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.gbutton = SDL_GamepadButtonEvent {
        r#type: if down {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN
        } else {
            SDL_EVENT_GAMEPAD_BUTTON_UP
        },
        which,
        button,
        down,
        ..Default::default()
    };
    ev
}

fn synth_axis_event(which: SDL_JoystickID, axis: SDL_GamepadAxis, value: i16) -> SDL_Event {
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.gaxis = SDL_GamepadAxisEvent {
        r#type: SDL_EVENT_GAMEPAD_AXIS_MOTION,
        which,
        axis: axis.0 as u8,
        value,
        ..Default::default()
    };
    ev
}

pub(crate) fn synth_removed_event(which: SDL_JoystickID) -> SDL_Event {
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.gdevice = SDL_GamepadDeviceEvent {
        r#type: SDL_EVENT_GAMEPAD_REMOVED,
        which,
        ..Default::default()
    };
    ev
}

/// Per-SC26 local chord state mirroring SDL `Pad`'s Guide-hold, Back-menu, and quit-combo fields.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sc26ChordState {
    pub(crate) raw_buttons: u32,
    pub(crate) prev_live_buttons: u32,
    pub(crate) back_waiting: bool,
    pub(crate) guide: Guide,
    pub(crate) guide_bit: u32,
}

/// How often the manager rescans for hotplugged physical SC26 HID endpoints.
const RESCAN_INTERVAL: Duration = Duration::from_secs(1);
/// How often a Bluetooth LE SC26 link refreshes lizard-off / IMU settings.
const BLE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
/// Upper bound on HID reports drained per tick so a flood never starves the event loop.
const MAX_REPORTS_PER_TICK: usize = 32;
/// Upper bound on buffered worker input reports if the UI/render loop stalls (lifecycle events are
/// never dropped).
const MAX_QUEUED_INPUT_EVENTS: usize = 128;
/// Upper bound on queued haptic output writes so slow links never build an unbounded backlog.
const MAX_QUEUED_HAPTIC_CMDS: usize = 32;
/// Bounded wait when `arbitrate_hid` asks the worker to close a USB-forwarded HID handle before
/// signaling `Registry::applied`.
const WORKER_PAUSE_ACK_TIMEOUT: Duration = Duration::from_millis(250);

/// One enumerated SC26 HID interface candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidDeviceInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub interface_number: i32,
    pub busid: Option<String>,
}

/// Returns whether raw HID identifiers belong to the SC26 vendor controller collection (excluding
/// non-SC26 Valve devices and lizard mouse/keyboard boot collections).
pub fn is_sc26_hid_ids(vid: u16, pid: u16, usage_page: u16, interface_number: i32) -> bool {
    is_sc26_hid_ids_for_os(vid, pid, usage_page, interface_number, cfg!(target_os = "macos"))
}

fn is_sc26_hid_ids_for_os(
    vid: u16,
    pid: u16,
    usage_page: u16,
    interface_number: i32,
    is_macos: bool,
) -> bool {
    if !sc26_hid::is_sc26(vid, pid) {
        return false;
    }
    if usage_page == HID_VENDOR_USAGE_PAGE {
        return true;
    }
    if sc26_hid::is_sc26_ble(vid, pid) && is_macos && interface_number <= 0 {
        // macOS IOHIDUserDevice exposes a single node per BLE HOGP peripheral whose primary
        // usage page (`kIOHIDPrimaryUsagePageKey`) is often 0x0001 (Generic Desktop) rather than
        // 0xFF00 even though the vendor HID collection is present on the same handle (nightjar#324).
        return true;
    }
    if usage_page == 0 {
        if sc26_hid::is_sc26_ble(vid, pid) {
            // Linux hidraw/uhid exposes a BLE HID-over-GATT device with interface -1 or 0.
            return interface_number <= 0;
        }
        return interface_number >= 2;
    }
    false
}

/// Returns whether an enumerated HID interface belongs to the SC26 vendor controller collection
/// (excluding the lizard mouse/keyboard boot collections on Windows, macOS, and Linux).
pub fn is_sc26_hid_interface(info: &HidDeviceInfo) -> bool {
    is_sc26_hid_ids(info.vid, info.pid, info.usage_page, info.interface_number)
}

/// Filters a raw enumerated HID node BEFORE reading OS path/USB-tree metadata so non-SC26 Valve
/// devices (Steam Deck, Valve Index, original Steam Controller) and SC26 lizard boot collections
/// never trigger `busid_of_path` (CfgMgr32 / `rusb` / sysfs) scans.
fn collect_sc26_candidate(
    found: &mut Vec<HidDeviceInfo>,
    vid: u16,
    pid: u16,
    usage_page: u16,
    interface_number: i32,
    read_path: impl FnOnce() -> Option<String>,
    resolve_busid: impl FnOnce(&str) -> Option<String>,
) {
    if !is_sc26_hid_ids(vid, pid, usage_page, interface_number) {
        return;
    }
    let Some(path) = read_path() else {
        return;
    };
    if found.iter().any(|existing| existing.path == path) {
        return;
    }
    // BLE HID-over-GATT links have no USB busid; skip OS USB-tree lookups for them too.
    let busid = (!sc26_hid::is_sc26_ble(vid, pid))
        .then(|| resolve_busid(&path))
        .flatten();
    found.push(HidDeviceInfo {
        path,
        vid,
        pid,
        usage_page,
        interface_number,
        busid,
    });
}

/// Filters enumerated HID entries to SC26 vendor interfaces and collapses duplicate interfaces
/// belonging to the same physical device (e.g. Linux hidraw nodes lacking parsed usage pages or
/// listing multiple collections on the same hidraw path).
pub fn select_sc26_interfaces(devices: Vec<HidDeviceInfo>) -> Vec<HidDeviceInfo> {
    let mut selected: Vec<HidDeviceInfo> = Vec::new();
    for info in devices.into_iter().filter(is_sc26_hid_interface) {
        if let Some(existing) = selected.iter_mut().find(|d| d.path == info.path) {
            if info.usage_page == HID_VENDOR_USAGE_PAGE
                && existing.usage_page != HID_VENDOR_USAGE_PAGE
            {
                *existing = info;
            }
            continue;
        }
        if let Some(busid) = info.busid.as_deref()
            && let Some(existing) = selected.iter_mut().find(|d| {
                d.vid == info.vid && d.pid == info.pid && d.busid.as_deref() == Some(busid)
            })
        {
            let prefer_new = (info.usage_page == HID_VENDOR_USAGE_PAGE
                && existing.usage_page != HID_VENDOR_USAGE_PAGE)
                || (info.usage_page == existing.usage_page
                    && info.interface_number < existing.interface_number);
            if prefer_new {
                *existing = info;
            }
            continue;
        }
        selected.push(info);
    }
    selected
}

/// Abstract HID handle implemented by SDL3's `SDL_hid_*` API in production and mocks in tests.
pub trait HidDevice: Send + 'static {
    fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String>;
    fn write_output(&mut self, report: &[u8]) -> Result<usize, String>;
    fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String>;
    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String>;
}

/// Returns whether a macOS HID open error string indicates TCC Input Monitoring denial
/// (`kIOReturnNotPermitted` / `0xe00002e2`, `nightjar#336`).
pub(crate) fn is_macos_hid_permission_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("0xe00002e2") || lower.contains("not permitted")
}

fn macos_input_monitoring_notice() -> String {
    crate::strings::tr(
        "Allow Nightjar in System Settings › Privacy & Security › Input Monitoring, then reopen Nightjar to use your Steam Controller.",
    )
    .to_owned()
}

/// Abstract HID enumeration and open backend.
pub trait HidBackend: Send + Sync + 'static {
    fn enumerate_sc26(&self) -> Vec<HidDeviceInfo>;
    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String>;

    /// Whether this backend runs on a platform (macOS) where raw HID opens can fail due to
    /// missing Input Monitoring permission (`kIOReturnNotPermitted`).
    fn checks_input_monitoring(&self) -> bool {
        cfg!(target_os = "macos")
    }

    /// Returns `true` when OS Input Monitoring permission is currently not granted.
    fn input_monitoring_missing(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            crate::stream::macos_activity::input_monitoring_missing()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// The TCC state as `macos_activity::InputMonitoringAccess` reads it (0 granted, 1 denied,
    /// 2 unknown/not-yet-asked), so the tracker can tell "never asked" from "refused".
    fn input_monitoring_access_raw(&self) -> i32 {
        #[cfg(target_os = "macos")]
        {
            use crate::stream::macos_activity::InputMonitoringAccess;
            match crate::stream::macos_activity::input_monitoring_access() {
                InputMonitoringAccess::Granted => 0,
                InputMonitoringAccess::Denied => 1,
                InputMonitoringAccess::Unknown => 2,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            0
        }
    }

    /// Prompts the OS to add Nightjar to Input Monitoring (at most once per process).
    fn request_input_monitoring(&self) {
        #[cfg(target_os = "macos")]
        {
            static REQUESTED: AtomicBool = AtomicBool::new(false);
            if !REQUESTED.swap(true, Ordering::AcqRel) {
                let _ = crate::stream::macos_activity::request_input_monitoring_access();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct OpenFailureOutcome {
    logged: bool,
    emit_permission_notice: bool,
}

#[derive(Default)]
struct OpenFailureTracker {
    failed_paths: HashMap<String, String>,
    permission_requested: bool,
    permission_notified: bool,
    /// Last TCC state seen (0 granted, 1 denied, 2 unknown): a change back to Unknown
    /// (not-yet-asked, e.g. after a reset) re-arms the explain-then-request sequence.
    last_access_raw: Option<i32>,
}

impl OpenFailureTracker {
    fn retain_present(&mut self, present_paths: &[&str]) {
        // Only the per-path failure record is forgotten (so a reappearing device logs
        // again). The permission flags stay sticky: the OS prompt is process-once, so
        // re-arming them on a transient empty enumeration would re-emit a notice that
        // has no prompt behind it, on every device flap.
        self.failed_paths
            .retain(|path, _| present_paths.contains(&path.as_str()));
    }

    fn note_opened(&mut self, path: &str, backend: &dyn HidBackend) {
        self.failed_paths.remove(path);
        // Re-arm only once an open has actually succeeded with permission granted:
        // that is the one transition that proves the notice has been acted on.
        if self.failed_paths.is_empty() && !backend.input_monitoring_missing() {
            self.permission_requested = false;
            self.permission_notified = false;
        }
    }

    fn note_failed(
        &mut self,
        path: &str,
        error: &str,
        backend: &dyn HidBackend,
    ) -> OpenFailureOutcome {
        let logged = self.failed_paths.get(path).map(String::as_str) != Some(error);
        if logged {
            self.failed_paths.insert(path.to_owned(), error.to_owned());
        }
        let mut emit_permission_notice = false;
        if backend.checks_input_monitoring() {
            // Re-arm when the state falls back to Unknown (not asked / reset): the next
            // failure explains again and may prompt again instead of staying spent forever.
            let raw = backend.input_monitoring_access_raw();
            if raw == 2 && self.last_access_raw == Some(1) {
                self.permission_requested = false;
                self.permission_notified = false;
            }
            self.last_access_raw = Some(raw);
        }
        if backend.checks_input_monitoring()
            && (is_macos_hid_permission_error(error) || backend.input_monitoring_missing())
        {
            // Explain first, prompt on the next failed attempt: the notice tells the user
            // where the grant lives before the OS prompt appears over the stream.
            if !self.permission_notified {
                self.permission_notified = true;
                emit_permission_notice = true;
            } else if !self.permission_requested {
                self.permission_requested = true;
                backend.request_input_monitoring();
            }
        }
        OpenFailureOutcome {
            logged,
            emit_permission_notice,
        }
    }

    fn clear(&mut self) {
        // Permission flags deliberately survive: they are process-sticky (see
        // retain_present), and a manager restart must not re-emit the notice.
        self.failed_paths.clear();
    }
}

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
pub struct SdlHidBackend;

impl HidBackend for SdlHidBackend {
    fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
        if cfg!(target_os = "ios") {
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
        found
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String> {
        let Some(_guard) = crate::stream::direct_motion::try_enter_gamepad_subsystem() else {
            return Err("SDL gamepad subsystem suspended".to_owned());
        };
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
pub struct LinuxHidrawBackend;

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
            let interface_number =
                std::fs::read_to_string(sys_dev.join("..").join("bInterfaceNumber"))
                    .ok()
                    .and_then(|s| parse_hex_interface(&s))
                    .unwrap_or(-1);
            collect_sc26_candidate(
                &mut found,
                vid,
                pid,
                0,
                interface_number,
                || Some(format!("/dev/{name}")),
                usb_arbitration::busid_of_path,
            );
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

fn query_feature_reply(
    dev: &mut dyn HidDevice,
    request: &[u8; FEATURE_REPORT_SIZE],
    expected_cmd: u8,
) -> Option<[u8; FEATURE_REPORT_SIZE]> {
    if dev.send_feature_report(request).is_err() {
        return None;
    }
    let mut reply = [0u8; FEATURE_REPORT_SIZE];
    for _ in 0..3 {
        reply.fill(0);
        reply[0] = FEATURES_REPORT_ID;
        if let Ok(n) = dev.get_feature_report(&mut reply)
            && n >= 3
            && reply[0] == FEATURES_REPORT_ID
            && reply[1] == expected_cmd
        {
            return Some(reply);
        }
    }
    None
}

/// Initializes a freshly opened SC26 HID handle (disabling lizard mode while keeping the firmware
/// Steam watchdog enabled) and queries firmware attributes (`0x83`, `0xF2`, `0xAE`) for `0x5500_0008`.
fn init_and_probe(dev: &mut dyn HidDevice, pid: u16) -> AttributesBuilder {
    let _ = dev.send_feature_report(&sc26_hid::build_clear_digital_mappings_request());
    let _ = dev.send_feature_report(&sc26_hid::build_link_settings_request(true, false));

    let mut builder = AttributesBuilder::for_pid(0, pid).unwrap_or_default();
    if let Some(reply) = query_feature_reply(
        dev,
        &sc26_hid::build_get_attributes_request(),
        CMD_GET_ATTRIBUTES_VALUES,
    ) {
        builder.apply_attributes_reply(&reply);
    }
    if let Some(reply) = query_feature_reply(
        dev,
        &sc26_hid::build_get_device_info_request(0),
        CMD_GET_DEVICE_INFO,
    ) {
        builder.apply_device_info_reply(&reply);
    }
    for tag in [STRING_ATTR_UNIT_SERIAL, STRING_ATTR_BOARD_SERIAL] {
        if let Some(reply) = query_feature_reply(
            dev,
            &sc26_hid::build_get_string_attribute_request(tag),
            CMD_GET_STRING_ATTRIBUTE,
        ) {
            builder.apply_string_attribute_reply(&reply);
        }
    }
    builder
}

fn restore_lizard_mode(dev: &mut dyn HidDevice) {
    // Stop rumble and restore default settings, digital mappings, keyboard/mouse lizard mode,
    // and the firmware watchdog when releasing any SC26 handle (USB, puck, or BLE) so the
    // controller keeps working on the desktop after Nightjar exits or releases it.
    let _ = dev.write_output(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let _ = dev.send_feature_report(&sc26_hid::build_load_default_settings_request());
    let _ = dev.send_feature_report(&sc26_hid::build_set_default_digital_mappings_request());
    let _ = dev.send_feature_report(&sc26_hid::build_link_settings_request(false, false));
}

/// Sentinel slot index for an open wireless puck receiver with no linked controller (or an
/// over-capacity controller beyond `MAX_PADS`).
const UNASSIGNED_SLOT: u8 = u8::MAX;

pub(crate) struct Sc26Controller {
    info: HidDeviceInfo,
    /// Owned directly in synchronous test mode (`Sc26Manager::with_backend`); `None` in worker
    /// mode where the `nightjar-sc26` thread exclusively owns all HID handles and I/O.
    device: Option<Box<dyn HidDevice>>,
    pub(crate) index: u8,
    pub(crate) sent_as: u8,
    /// `true` for wired USB (`0x1302`), BLE (`0x1303`), and wireless pucks (`0x1304`) with an
    /// active linked Steam Controller; `false` for an idle wireless puck receiver.
    pub(crate) linked: bool,
    pub(crate) refused: bool,
    pub(crate) announced: bool,
    needs_probe: bool,
    seen_generation: u64,
    attributes: AttributesBuilder,
    trackpads: TrackpadTracker,
    pub(crate) last_input: InputReport,
    last_battery: Option<sc26_hid::BatteryReport>,
    accel_rate_hz: u16,
    gyro_rate_hz: u16,
    last_accel_at: Option<Instant>,
    last_gyro_at: Option<Instant>,
    last_keepalive_at: Instant,
    imu_enabled: bool,
    prev_local_buttons: u32,
    prev_local_axes: [i16; 4],
    pub(crate) chord: Sc26ChordState,
}

impl Drop for Sc26Controller {
    fn drop(&mut self) {
        if self.linked
            && let Some(device) = self.device.as_deref_mut()
        {
            restore_lizard_mode(device);
        }
    }
}

/// Decoded SC26 host event captured off-lock during non-blocking HID draining.
pub enum Sc26QueuedEvent {
    Input {
        index: u8,
        slot: u8,
        decoded: InputReport,
        touches: [Option<sc26_hid::TrackpadEvent>; 2],
        send_accel: bool,
        send_gyro: bool,
    },
    Battery {
        slot: u8,
        state: u8,
        percentage: u8,
    },
}

/// Result of draining SC26 HID handles outside the `InputQueue` mutex.
#[derive(Default)]
pub struct Sc26Drained {
    pub removed_slots: Vec<u8>,
    pub cancelled_touches: Vec<(u8, sc26_hid::TrackpadEvent)>,
    pub events: Vec<Sc26QueuedEvent>,
    pub local_events: Vec<SDL_Event>,
    /// True when an idle wireless puck transitioned to linked during this drain.
    pub linked_any: bool,
}

impl Sc26Drained {
    pub fn is_empty(&self) -> bool {
        self.removed_slots.is_empty() && self.cancelled_touches.is_empty() && self.events.is_empty()
    }

    /// True when flushing to `InputQueue` has work given whether live stream input is active.
    pub fn has_host_work(&self, send_live: bool) -> bool {
        !self.removed_slots.is_empty()
            || !self.cancelled_touches.is_empty()
            || (send_live && !self.events.is_empty())
    }
}

fn motion_due(last: &mut Option<Instant>, rate_hz: u16, now: Instant) -> bool {
    if rate_hz == 0 {
        return false;
    }
    let interval = Duration::from_nanos(1_000_000_000 / u64::from(rate_hz));
    match *last {
        None => {
            *last = Some(now);
            true
        }
        Some(prev) if now.saturating_duration_since(prev) >= interval => {
            *last = if now.saturating_duration_since(prev) < interval.saturating_mul(2) {
                Some(prev + interval)
            } else {
                Some(now)
            };
            true
        }
        Some(_) => false,
    }
}

impl Sc26Controller {
    fn is_ble(&self) -> bool {
        sc26_hid::is_sc26_ble(self.info.vid, self.info.pid)
    }

    fn is_puck(&self) -> bool {
        sc26_hid::is_sc26_puck(self.info.vid, self.info.pid)
    }

    fn pad_identity(&self) -> PadIdentity {
        PadIdentity {
            vid: self.info.vid,
            pid: self.info.pid,
            busid: self.info.busid.clone(),
            seen: self.seen_generation,
        }
    }

    fn key(&self) -> String {
        if self.is_ble() {
            format!("ble:{:04x}:{:04x}", self.info.vid, self.info.pid)
        } else {
            format!("usb:{:04x}:{:04x}", self.info.vid, self.info.pid)
        }
    }

    fn name(&self) -> String {
        sc26_hid::product_name(self.info.pid).to_owned()
    }

    fn sync_imu(&mut self, want: bool) -> bool {
        if self.imu_enabled == want {
            return false;
        }
        if let Some(device) = self.device.as_deref_mut() {
            let _ = device.send_feature_report(&sc26_hid::build_set_imu_mode_request(want));
        }
        self.imu_enabled = want;
        true
    }

    /// Runs hardware lizard-disable + attribute feature queries outside `InputQueue` locks
    /// when a controller needs a fresh probe (e.g. after reconnect `reset()`).
    fn probe_if_needed(&mut self) {
        if !self.linked || !self.needs_probe || self.refused {
            return;
        }
        let Some(device) = self.device.as_deref_mut() else {
            return;
        };
        let fresh = init_and_probe(device, self.info.pid);
        if fresh.build().valid_mask != 0 {
            self.attributes = fresh;
        }
        self.needs_probe = false;
    }

    /// Sends `ControllerIdentity`, `0x5500_0008` (`SteamAttributes`, when announcing as Steam and
    /// probe succeeded), and controller arrival in order with zero HID I/O under the `InputQueue`
    /// mutex.
    fn announce(&mut self, active_mask: u16, motion: bool, forced_ctype: u8, queue: &mut InputQueue) {
        if !self.linked || self.refused || usize::from(self.sent_as) >= MAX_PADS {
            return;
        }
        let slot = self.sent_as;
        let (kind, caps, supported_buttons) = sc26_arrival_spec(forced_ctype, motion);
        let _ = queue.send_controller_identity(slot, self.info.vid, self.info.pid);
        if kind == LI_CTYPE_STEAM {
            let attrs = self.attributes.build_for_slot(slot);
            if attrs.valid_mask != 0 {
                let _ = queue.send_steam_attributes(attrs);
            }
        }
        let _ = queue.send_controller_arrival(slot, active_mask, kind, supported_buttons, caps);
        self.announced = true;
        if let Some(battery) = self.last_battery {
            let _ = queue.send_controller_battery(slot, battery.state, battery.percentage);
        }
    }

    fn apply_input_report(
        &mut self,
        decoded: InputReport,
        motion: bool,
        now: Instant,
        out: &mut Vec<Sc26QueuedEvent>,
        local_events: &mut Vec<SDL_Event>,
    ) {
        if !self.linked {
            return;
        }
        let has_local_id = usize::from(self.index) < MAX_PADS;
        let which = sc26_joystick_id(self.index);
        self.last_input = decoded;
        let sdl_buttons = moonlight_buttons_to_sdl_mask(decoded.buttons);
        let changed = sdl_buttons ^ self.prev_local_buttons;
        if changed != 0 {
            if has_local_id {
                for bit in 0..BUTTON_MAP.len() {
                    if changed & (1u32 << bit) != 0 {
                        let down = sdl_buttons & (1u32 << bit) != 0;
                        local_events.push(synth_button_event(which, bit as u8, down));
                    }
                }
            }
            self.prev_local_buttons = sdl_buttons;
        }
        let axes = [
            decoded.left_stick.0,
            invert(decoded.left_stick.1),
            trigger_u8_to_sdl_i16(decoded.left_trigger),
            trigger_u8_to_sdl_i16(decoded.right_trigger),
        ];
        const LOCAL_AXES: [SDL_GamepadAxis; 4] = [
            SDL_GAMEPAD_AXIS_LEFTX,
            SDL_GAMEPAD_AXIS_LEFTY,
            SDL_GAMEPAD_AXIS_LEFT_TRIGGER,
            SDL_GAMEPAD_AXIS_RIGHT_TRIGGER,
        ];
        for (idx, axis) in LOCAL_AXES.into_iter().enumerate() {
            if axes[idx] != self.prev_local_axes[idx] {
                if has_local_id {
                    local_events.push(synth_axis_event(which, axis, axes[idx]));
                }
                self.prev_local_axes[idx] = axes[idx];
            }
        }
        if !self.refused && self.announced {
            let touches = self.trackpads.update(decoded.left_pad, decoded.right_pad);
            let send_accel = motion && motion_due(&mut self.last_accel_at, self.accel_rate_hz, now);
            let send_gyro = motion && motion_due(&mut self.last_gyro_at, self.gyro_rate_hz, now);
            out.push(Sc26QueuedEvent::Input {
                index: self.index,
                slot: self.sent_as,
                decoded,
                touches,
                send_accel,
                send_gyro,
            });
        }
    }

    fn apply_battery_report(
        &mut self,
        battery: sc26_hid::BatteryReport,
        out: &mut Vec<Sc26QueuedEvent>,
    ) {
        if !self.linked {
            return;
        }
        let changed = self.last_battery != Some(battery);
        self.last_battery = Some(battery);
        if changed && !self.refused && self.announced {
            out.push(Sc26QueuedEvent::Battery {
                slot: self.sent_as,
                state: battery.state,
                percentage: battery.percentage,
            });
        }
    }

    pub(crate) fn take_cancelled_contacts(&mut self) -> Vec<(u8, sc26_hid::TrackpadEvent)> {
        self.trackpads
            .cancel_all()
            .into_iter()
            .flatten()
            .map(|ev| (self.sent_as, ev))
            .collect()
    }

    fn cancel_contacts(&mut self, queue: &mut InputQueue) {
        for (slot, ev) in self.take_cancelled_contacts() {
            let _ = queue.send_controller_touch(
                slot,
                ev.event,
                ev.touchpad,
                ev.pointer_id,
                0.0,
                0.0,
                0.0,
            );
        }
    }

    fn preview_raw(&self) -> (u32, [i16; 6]) {
        let r = self.last_input;
        let trig = |v: u8| ((i32::from(v) * 32767) / 255) as i16;
        (
            r.buttons,
            [
                r.left_stick.0,
                r.left_stick.1,
                r.right_stick.0,
                r.right_stick.1,
                trig(r.left_trigger),
                trig(r.right_trigger),
            ],
        )
    }
}

enum WorkerCmd {
    EnsureScanning {
        arbitration: Registry,
        force_scan: bool,
    },
    UpdateArbitration {
        arbitration: Registry,
        ack: Option<mpsc::SyncSender<()>>,
    },
    PausePaths(Vec<String>),
    ResumePaths {
        paths: Vec<String>,
        arbitration: Registry,
    },
    ClosePath(String),
    WriteOutput {
        path: String,
        data: [u8; FEATURE_REPORT_SIZE],
        len: usize,
    },
    SendSettings {
        path: String,
        report: [u8; FEATURE_REPORT_SIZE],
        reapply_ble_link: bool,
    },
    SetImu {
        path: String,
        enabled: bool,
    },
    Reset {
        epoch: u64,
    },
    CloseAll {
        epoch: u64,
    },
    Shutdown,
}

enum WorkerEvent {
    Opened {
        epoch: u64,
        info: HidDeviceInfo,
        attributes: AttributesBuilder,
        seen_generation: u64,
        linked: bool,
        initial_input: Option<InputReport>,
        initial_battery: Option<sc26_hid::BatteryReport>,
    },
    Linked {
        epoch: u64,
        path: String,
        attributes: AttributesBuilder,
    },
    Unlinked {
        epoch: u64,
        path: String,
    },
    Probed {
        epoch: u64,
        path: String,
        attributes: AttributesBuilder,
    },
    Vanished {
        epoch: u64,
        path: String,
    },
    Paused {
        epoch: u64,
        path: String,
        identity: PadIdentity,
    },
    Unpaused {
        epoch: u64,
        path: String,
    },
    Input {
        epoch: u64,
        path: String,
        decoded: InputReport,
        at: Instant,
    },
    Battery {
        epoch: u64,
        path: String,
        battery: sc26_hid::BatteryReport,
    },
    Disconnected {
        epoch: u64,
        path: String,
    },
    PermissionRequired {
        epoch: u64,
    },
}

impl WorkerEvent {
    fn epoch(&self) -> u64 {
        match self {
            Self::Opened { epoch, .. }
            | Self::Linked { epoch, .. }
            | Self::Unlinked { epoch, .. }
            | Self::Probed { epoch, .. }
            | Self::Vanished { epoch, .. }
            | Self::Paused { epoch, .. }
            | Self::Unpaused { epoch, .. }
            | Self::Input { epoch, .. }
            | Self::Battery { epoch, .. }
            | Self::Disconnected { epoch, .. }
            | Self::PermissionRequired { epoch } => *epoch,
        }
    }
}

enum WorkerReport {
    Linked {
        path: String,
        attributes: AttributesBuilder,
    },
    Unlinked {
        path: String,
    },
    Input {
        path: String,
        decoded: InputReport,
        at: Instant,
    },
    Battery {
        path: String,
        battery: sc26_hid::BatteryReport,
    },
    Disconnected {
        path: String,
    },
}

impl WorkerReport {
    fn path(&self) -> &str {
        match self {
            Self::Linked { path, .. }
            | Self::Unlinked { path }
            | Self::Input { path, .. }
            | Self::Battery { path, .. }
            | Self::Disconnected { path } => path,
        }
    }
}

#[derive(Default)]
struct WorkerInbox {
    cmds: VecDeque<WorkerCmd>,
    haptic_count: usize,
}

#[derive(Default)]
struct WorkerOutbox {
    events: VecDeque<WorkerEvent>,
    input_count: usize,
}

#[derive(Default)]
struct WorkerShared {
    inbox: Mutex<WorkerInbox>,
    inbox_wake: Condvar,
    outbox: Mutex<WorkerOutbox>,
    has_events: AtomicBool,
}

struct WorkerDevice {
    info: HidDeviceInfo,
    device: Box<dyn HidDevice>,
    seen_generation: u64,
    linked: bool,
    last_keepalive_at: Instant,
    imu_enabled: bool,
}

impl WorkerDevice {
    fn is_ble(&self) -> bool {
        sc26_hid::is_sc26_ble(self.info.vid, self.info.pid)
    }

    fn is_puck(&self) -> bool {
        sc26_hid::is_sc26_puck(self.info.vid, self.info.pid)
    }

    fn pad_identity(&self) -> PadIdentity {
        PadIdentity {
            vid: self.info.vid,
            pid: self.info.pid,
            busid: self.info.busid.clone(),
            seen: self.seen_generation,
        }
    }

    fn sync_imu(&mut self, want: bool) {
        if !self.linked {
            self.imu_enabled = false;
            return;
        }
        if self.imu_enabled != want {
            let _ = self
                .device
                .send_feature_report(&sc26_hid::build_set_imu_mode_request(want));
            self.imu_enabled = want;
        }
    }
}

impl Drop for WorkerDevice {
    fn drop(&mut self) {
        if self.linked {
            restore_lizard_mode(self.device.as_mut());
        }
    }
}

/// Dedicated `nightjar-sc26` background worker owning all blocking `SDL_hid_*` enumeration,
/// `open`, `init_and_probe`, report reading, BLE keep-alive, output/feature writes, and BLE
/// close cleanup so the main render/present thread never stalls on HID I/O.
struct Sc26Worker {
    shared: Arc<WorkerShared>,
    thread: Option<JoinHandle<()>>,
}

impl Sc26Worker {
    fn spawn(
        backend: Arc<dyn HidBackend>,
        arbitration: Registry,
        epoch: u64,
        rescan_interval: Duration,
        ble_keepalive_interval: Duration,
    ) -> Option<Self> {
        let shared = Arc::new(WorkerShared::default());
        let worker_shared = Arc::clone(&shared);
        match std::thread::Builder::new()
            .name("nightjar-sc26".into())
            .spawn(move || {
                run_sc26_worker(
                    backend,
                    arbitration,
                    epoch,
                    rescan_interval,
                    ble_keepalive_interval,
                    worker_shared,
                );
            }) {
            Ok(thread) => Some(Self {
                shared,
                thread: Some(thread),
            }),
            Err(error) => {
                eprintln!("nightjar: SC26 HID worker thread failed: {error}");
                None
            }
        }
    }

    fn send(&self, cmd: WorkerCmd) {
        let mut inbox = self.shared.inbox.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(cmd, WorkerCmd::WriteOutput { .. }) {
            while inbox.haptic_count >= MAX_QUEUED_HAPTIC_CMDS {
                if let Some(pos) = inbox
                    .cmds
                    .iter()
                    .position(|c| matches!(c, WorkerCmd::WriteOutput { .. }))
                {
                    inbox.cmds.remove(pos);
                    inbox.haptic_count = inbox.haptic_count.saturating_sub(1);
                } else {
                    break;
                }
            }
            inbox.haptic_count += 1;
        }
        inbox.cmds.push_back(cmd);
        self.shared.inbox_wake.notify_one();
    }

    fn has_events(&self) -> bool {
        self.shared.has_events.load(Ordering::Acquire)
    }

    fn drain_events(&self, epoch: u64, into: &mut VecDeque<WorkerEvent>) {
        if !self.has_events() {
            return;
        }
        let mut outbox = self.shared.outbox.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(ev) = outbox.events.pop_front() {
            if matches!(ev, WorkerEvent::Input { .. }) {
                outbox.input_count = outbox.input_count.saturating_sub(1);
            }
            if ev.epoch() == epoch {
                into.push_back(ev);
            }
        }
        self.shared.has_events.store(false, Ordering::Release);
    }

    fn shutdown(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.send(WorkerCmd::Shutdown);
            let _ = thread.join();
        }
    }
}

impl Drop for Sc26Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn push_worker_event(shared: &WorkerShared, ev: WorkerEvent) {
    let mut outbox = shared.outbox.lock().unwrap_or_else(|p| p.into_inner());
    if matches!(ev, WorkerEvent::Input { .. }) {
        while outbox.input_count >= MAX_QUEUED_INPUT_EVENTS {
            if let Some(pos) = outbox
                .events
                .iter()
                .position(|e| matches!(e, WorkerEvent::Input { .. }))
            {
                outbox.events.remove(pos);
                outbox.input_count = outbox.input_count.saturating_sub(1);
            } else {
                break;
            }
        }
        outbox.input_count += 1;
    }
    outbox.events.push_back(ev);
    shared.has_events.store(true, Ordering::Release);
}

struct InitialWorkerReports {
    linked: bool,
    initial_input: Option<InputReport>,
    initial_battery: Option<sc26_hid::BatteryReport>,
}

fn drain_initial_worker_reports(
    dev: &mut dyn HidDevice,
    is_puck: bool,
) -> Option<InitialWorkerReports> {
    let mut buf = [0u8; FEATURE_REPORT_SIZE];
    let mut linked = !is_puck;
    let mut initial_input = None;
    let mut initial_battery = None;
    for _ in 0..MAX_REPORTS_PER_TICK {
        let len = match dev.read_timeout(&mut buf, 0) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return None,
        };
        let report = &buf[..len];
        match sc26_hid::decode_wireless_event(report) {
            Some(WirelessEvent::Disconnected) => {
                if is_puck {
                    linked = false;
                    initial_input = None;
                    initial_battery = None;
                    continue;
                }
                return None;
            }
            Some(WirelessEvent::Connected) => {
                if is_puck {
                    linked = true;
                }
                continue;
            }
            None => {}
        }
        if let Some(decoded) = sc26_hid::decode_input_report(report) {
            linked = true;
            initial_input = Some(decoded);
        } else if linked
            && len >= BATTERY_REPORT_SIZE
            && report[0] == BATTERY_REPORT_ID
            && let Some(battery) = sc26_hid::decode_battery_report(report)
        {
            initial_battery = Some(battery);
        }
    }
    Some(InitialWorkerReports {
        linked,
        initial_input,
        initial_battery,
    })
}

fn run_sc26_worker(
    backend: Arc<dyn HidBackend>,
    mut arbitration: Registry,
    mut epoch: u64,
    rescan_interval: Duration,
    ble_keepalive_interval: Duration,
    shared: Arc<WorkerShared>,
) {
    let mut devices: Vec<WorkerDevice> = Vec::new();
    let mut paused: Vec<(String, PadIdentity)> = Vec::new();
    let mut open_failures = OpenFailureTracker::default();
    let mut scanning = true;
    let mut force_scan = true;
    let mut last_scan: Option<Instant> = None;

    loop {
        let pending_cmds = {
            let mut inbox = shared.inbox.lock().unwrap_or_else(|p| p.into_inner());
            inbox.haptic_count = 0;
            std::mem::take(&mut inbox.cmds)
        };
        for cmd in pending_cmds {
            match cmd {
                WorkerCmd::Shutdown => {
                    devices.clear();
                    return;
                }
                WorkerCmd::CloseAll { epoch: new_epoch } => {
                    epoch = new_epoch;
                    devices.clear();
                    paused.clear();
                    open_failures.clear();
                    scanning = false;
                    force_scan = false;
                    last_scan = None;
                }
                WorkerCmd::EnsureScanning {
                    arbitration: reg,
                    force_scan: force,
                } => {
                    arbitration = reg;
                    if !scanning || force {
                        scanning = true;
                        force_scan = true;
                    }
                }
                WorkerCmd::UpdateArbitration {
                    arbitration: reg,
                    ack,
                } => {
                    arbitration = reg;
                    let forwarded = arbitration.forwarded();
                    if !devices.is_empty() || !paused.is_empty() {
                        let open: Vec<(usize, PadIdentity)> = devices
                            .iter()
                            .enumerate()
                            .map(|(i, d)| (i, d.pad_identity()))
                            .collect();
                        let pause_base = open.len();
                        let paused_ids: Vec<(usize, PadIdentity)> = paused
                            .iter()
                            .enumerate()
                            .map(|(i, (_, id))| (pause_base + i, id.clone()))
                            .collect();
                        let plan = usb_arbitration::plan(&open, &paused_ids, &forwarded);
                        let to_pause: Vec<String> = plan
                            .pause
                            .into_iter()
                            .filter_map(|i| devices.get(i).map(|d| d.info.path.clone()))
                            .collect();
                        for path in to_pause {
                            if let Some(pos) = devices.iter().position(|d| d.info.path == path) {
                                let gone = devices.remove(pos);
                                let identity = gone.pad_identity();
                                drop(gone);
                                if !paused.iter().any(|(p, _)| *p == path) {
                                    paused.push((path.clone(), identity.clone()));
                                }
                                push_worker_event(
                                    &shared,
                                    WorkerEvent::Paused {
                                        epoch,
                                        path,
                                        identity,
                                    },
                                );
                            }
                        }
                        let to_resume: Vec<String> = plan
                            .resume
                            .into_iter()
                            .filter_map(|i| {
                                i.checked_sub(pause_base)
                                    .and_then(|idx| paused.get(idx))
                                    .map(|(p, _)| p.clone())
                            })
                            .collect();
                        if !to_resume.is_empty() {
                            for path in to_resume {
                                paused.retain(|(p, _)| *p != path);
                                push_worker_event(&shared, WorkerEvent::Unpaused { epoch, path });
                            }
                            if scanning {
                                force_scan = true;
                            }
                        }
                    }
                    if let Some(ack) = ack {
                        let _ = ack.try_send(());
                    }
                }
                WorkerCmd::PausePaths(paths) => {
                    for path in paths {
                        if let Some(pos) = devices.iter().position(|d| d.info.path == path) {
                            let gone = devices.remove(pos);
                            let identity = gone.pad_identity();
                            drop(gone);
                            if !paused.iter().any(|(p, _)| *p == path) {
                                paused.push((path, identity));
                            }
                        }
                    }
                }
                WorkerCmd::ResumePaths {
                    paths,
                    arbitration: reg,
                } => {
                    arbitration = reg;
                    for path in &paths {
                        paused.retain(|(p, _)| p != path);
                    }
                    if scanning {
                        force_scan = true;
                    }
                }
                WorkerCmd::ClosePath(path) => {
                    devices.retain(|d| d.info.path != path);
                }
                WorkerCmd::WriteOutput { path, data, len } => {
                    if let Some(dev) = devices.iter_mut().find(|d| d.info.path == path) {
                        let _ = dev.device.write_output(&data[..len]);
                    }
                }
                WorkerCmd::SendSettings {
                    path,
                    report,
                    reapply_ble_link,
                } => {
                    if let Some(dev) = devices.iter_mut().find(|d| d.info.path == path)
                        && dev.device.send_feature_report(&report).is_ok()
                        && reapply_ble_link
                    {
                        let _ =
                            dev.device
                                .send_feature_report(&sc26_hid::build_link_settings_request(
                                    true,
                                    dev.imu_enabled,
                                ));
                    }
                }
                WorkerCmd::SetImu { path, enabled } => {
                    if let Some(dev) = devices.iter_mut().find(|d| d.info.path == path) {
                        dev.sync_imu(enabled);
                    }
                }
                WorkerCmd::Reset { epoch: reset_epoch } => {
                    if reset_epoch == epoch {
                        for dev in &mut devices {
                            if !dev.linked {
                                continue;
                            }
                            dev.sync_imu(false);
                            let attributes = init_and_probe(dev.device.as_mut(), dev.info.pid);
                            push_worker_event(
                                &shared,
                                WorkerEvent::Probed {
                                    epoch,
                                    path: dev.info.path.clone(),
                                    attributes,
                                },
                            );
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        let windows_usb_opening = cfg!(windows) && arbitration.any_opening();
        if scanning
            && !windows_usb_opening
            && (force_scan
                || last_scan.is_none_or(|at| now.saturating_duration_since(at) >= rescan_interval))
        {
            force_scan = false;
            last_scan = Some(now);
            let enumerated = select_sc26_interfaces(backend.enumerate_sc26());
            let present_paths: Vec<&str> = enumerated.iter().map(|d| d.path.as_str()).collect();
            open_failures.retain_present(&present_paths);
            let mut pi = 0;
            while pi < paused.len() {
                if !present_paths.contains(&paused[pi].0.as_str()) {
                    let (path, _) = paused.remove(pi);
                    push_worker_event(&shared, WorkerEvent::Unpaused { epoch, path });
                } else {
                    pi += 1;
                }
            }
            let mut di = 0;
            while di < devices.len() {
                if !present_paths.contains(&devices[di].info.path.as_str()) {
                    let gone = devices.remove(di);
                    let path = gone.info.path.clone();
                    drop(gone);
                    push_worker_event(&shared, WorkerEvent::Vanished { epoch, path });
                } else {
                    di += 1;
                }
            }

            let forwarded = arbitration.forwarded();
            let generation = arbitration.generation();
            for info in enumerated {
                if devices.iter().any(|d| d.info.path == info.path)
                    || paused.iter().any(|(p, _)| *p == info.path)
                    || devices.len() >= MAX_PADS
                {
                    continue;
                }
                let identity = PadIdentity {
                    vid: info.vid,
                    pid: info.pid,
                    busid: info.busid.clone(),
                    seen: generation,
                };
                if !forwarded.is_empty() {
                    let mut open: Vec<(usize, PadIdentity)> = devices
                        .iter()
                        .enumerate()
                        .map(|(i, d)| (i, d.pad_identity()))
                        .collect();
                    let candidate_key = open.len();
                    open.push((candidate_key, identity.clone()));
                    let paused_ids: Vec<(usize, PadIdentity)> = paused
                        .iter()
                        .enumerate()
                        .map(|(i, (_, id))| (candidate_key + 1 + i, id.clone()))
                        .collect();
                    if usb_arbitration::plan(&open, &paused_ids, &forwarded)
                        .pause
                        .contains(&candidate_key)
                    {
                        paused.push((info.path.clone(), identity.clone()));
                        push_worker_event(
                            &shared,
                            WorkerEvent::Paused {
                                epoch,
                                path: info.path,
                                identity,
                            },
                        );
                        continue;
                    }
                }
                let mut device = match backend.open(&info.path) {
                    Ok(device) => {
                        open_failures.note_opened(&info.path, backend.as_ref());
                        device
                    }
                    Err(error) => {
                        let outcome =
                            open_failures.note_failed(&info.path, &error, backend.as_ref());
                        if outcome.logged {
                            eprintln!(
                                "nightjar: SC26 HID open failed for {}: {error}",
                                info.path
                            );
                        }
                        if outcome.emit_permission_notice {
                            push_worker_event(&shared, WorkerEvent::PermissionRequired { epoch });
                        }
                        continue;
                    }
                };
                let is_puck = sc26_hid::is_sc26_puck(info.vid, info.pid);
                let (attributes, initial) = if is_puck {
                    let Some(initial) = drain_initial_worker_reports(device.as_mut(), true) else {
                        continue;
                    };
                    let attributes = if initial.linked {
                        init_and_probe(device.as_mut(), info.pid)
                    } else {
                        AttributesBuilder::for_pid(0, info.pid).unwrap_or_default()
                    };
                    (attributes, initial)
                } else {
                    let attributes = init_and_probe(device.as_mut(), info.pid);
                    let Some(initial) = drain_initial_worker_reports(device.as_mut(), false) else {
                        continue;
                    };
                    (attributes, initial)
                };
                let opened_info = info.clone();
                devices.push(WorkerDevice {
                    info,
                    device,
                    seen_generation: generation,
                    linked: initial.linked,
                    last_keepalive_at: Instant::now(),
                    imu_enabled: false,
                });
                push_worker_event(
                    &shared,
                    WorkerEvent::Opened {
                        epoch,
                        info: opened_info,
                        attributes,
                        seen_generation: generation,
                        linked: initial.linked,
                        initial_input: initial.initial_input,
                        initial_battery: initial.initial_battery,
                    },
                );
            }
        }

        let poll_started = Instant::now();
        let mut received_any = false;
        let single_device = devices.len() == 1;
        let mut buf = [0u8; FEATURE_REPORT_SIZE];
        let mut i = 0;
        while i < devices.len() {
            let now = Instant::now();
            if devices[i].linked
                && now.saturating_duration_since(devices[i].last_keepalive_at)
                    >= ble_keepalive_interval
            {
                devices[i].last_keepalive_at = now;
                if devices[i].is_ble() {
                    let imu_enabled = devices[i].imu_enabled;
                    let _ = devices[i]
                        .device
                        .send_feature_report(&sc26_hid::build_clear_digital_mappings_request());
                    let _ = devices[i]
                        .device
                        .send_feature_report(&sc26_hid::build_link_settings_request(
                            true,
                            imu_enabled,
                        ));
                } else {
                    // USB and Wireless Puck also keep SETTING_STEAM_WATCHDOG_ENABLE armed so a
                    // crash recovers lizard mode; pet the watchdog without altering host-set IMU.
                    let _ = devices[i]
                        .device
                        .send_feature_report(&sc26_hid::build_disable_lizard_mode_request());
                }
            }
            let mut alive = true;
            for iter in 0..MAX_REPORTS_PER_TICK {
                let timeout_ms = if single_device && iter == 0 { 4 } else { 0 };
                let len = match devices[i].device.read_timeout(&mut buf, timeout_ms) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => {
                        alive = false;
                        break;
                    }
                };
                received_any = true;
                let report = &buf[..len];
                match sc26_hid::decode_wireless_event(report) {
                    Some(WirelessEvent::Disconnected) => {
                        if devices[i].is_puck() {
                            if devices[i].linked {
                                devices[i].linked = false;
                                devices[i].imu_enabled = false;
                                push_worker_event(
                                    &shared,
                                    WorkerEvent::Unlinked {
                                        epoch,
                                        path: devices[i].info.path.clone(),
                                    },
                                );
                            }
                            continue;
                        }
                        alive = false;
                        break;
                    }
                    Some(WirelessEvent::Connected) => {
                        if devices[i].is_puck() && !devices[i].linked {
                            devices[i].linked = true;
                            let pid = devices[i].info.pid;
                            let attributes = init_and_probe(devices[i].device.as_mut(), pid);
                            push_worker_event(
                                &shared,
                                WorkerEvent::Linked {
                                    epoch,
                                    path: devices[i].info.path.clone(),
                                    attributes,
                                },
                            );
                        }
                        continue;
                    }
                    None => {}
                }
                if let Some(decoded) = sc26_hid::decode_input_report(report) {
                    if devices[i].is_puck() && !devices[i].linked {
                        devices[i].linked = true;
                        let pid = devices[i].info.pid;
                        let attributes = init_and_probe(devices[i].device.as_mut(), pid);
                        push_worker_event(
                            &shared,
                            WorkerEvent::Linked {
                                epoch,
                                path: devices[i].info.path.clone(),
                                attributes,
                            },
                        );
                    }
                    push_worker_event(
                        &shared,
                        WorkerEvent::Input {
                            epoch,
                            path: devices[i].info.path.clone(),
                            decoded,
                            at: Instant::now(),
                        },
                    );
                } else if devices[i].linked
                    && len >= BATTERY_REPORT_SIZE
                    && report[0] == BATTERY_REPORT_ID
                    && let Some(battery) = sc26_hid::decode_battery_report(report)
                {
                    push_worker_event(
                        &shared,
                        WorkerEvent::Battery {
                            epoch,
                            path: devices[i].info.path.clone(),
                            battery,
                        },
                    );
                }
            }
            if !alive {
                let gone = devices.remove(i);
                let path = gone.info.path.clone();
                drop(gone);
                push_worker_event(&shared, WorkerEvent::Disconnected { epoch, path });
            } else {
                i += 1;
            }
        }

        let inbox = shared.inbox.lock().unwrap_or_else(|p| p.into_inner());
        if !inbox.cmds.is_empty() {
            continue;
        }
        if !scanning && devices.is_empty() {
            drop(shared.inbox_wake.wait(inbox));
        } else if devices.is_empty() {
            let wait = if windows_usb_opening {
                rescan_interval
            } else {
                last_scan
                    .and_then(|at| rescan_interval.checked_sub(at.elapsed()))
                    .unwrap_or(rescan_interval)
            };
            if !wait.is_zero() {
                drop(shared.inbox_wake.wait_timeout(inbox, wait));
            }
        } else if !received_any
            && (!single_device || poll_started.elapsed() < Duration::from_millis(1))
        {
            drop(
                shared
                    .inbox_wake
                    .wait_timeout(inbox, Duration::from_millis(2)),
            );
        }
    }
}

enum Sc26Driver {
    Sync(Arc<dyn HidBackend>),
    Async {
        backend: Arc<dyn HidBackend>,
        worker: Option<Sc26Worker>,
        scanning: bool,
        epoch: u64,
        rescan_interval: Duration,
        ble_keepalive_interval: Duration,
        staged_events: VecDeque<WorkerEvent>,
        pending_reports: VecDeque<WorkerReport>,
    },
}

enum SyncDrainOutcome {
    Alive,
    Removed,
}

/// Manages all directly claimed physical Steam Controller (2026) HID devices alongside SDL pads.
pub struct Sc26Manager {
    driver: Sc26Driver,
    controllers: Vec<Sc26Controller>,
    paused: Vec<(String, PadIdentity)>,
    open_failures: OpenFailureTracker,
    permission_notice: Option<String>,
    last_scan: Option<Instant>,
    sdl_taken: [bool; MAX_PADS],
    one_player: bool,
    limit: u8,
    forced_ctype: u8,
}

impl Default for Sc26Manager {
    fn default() -> Self {
        #[cfg(target_os = "linux")]
        let backend: Arc<dyn HidBackend> = Arc::new(LinuxHidrawBackend);
        #[cfg(not(target_os = "linux"))]
        let backend: Arc<dyn HidBackend> = Arc::new(SdlHidBackend);
        Self::with_worker_backend(backend)
    }
}

impl Drop for Sc26Manager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Sc26Manager {
    /// Creates a synchronous `Sc26Manager` backed by `backend` (used by deterministic unit tests).
    pub fn with_backend(backend: Arc<dyn HidBackend>) -> Self {
        Self {
            driver: Sc26Driver::Sync(backend),
            controllers: Vec::new(),
            paused: Vec::new(),
            open_failures: OpenFailureTracker::default(),
            permission_notice: None,
            last_scan: None,
            sdl_taken: [false; MAX_PADS],
            one_player: false,
            limit: MAX_PADS as u8,
            forced_ctype: CTYPE_UNKNOWN,
        }
    }

    /// Creates an asynchronous `Sc26Manager` whose HID enumeration, probing, keep-alive, reading,
    /// output/feature writes, and BLE close cleanup run on a dedicated `nightjar-sc26` thread.
    pub fn with_worker_backend(backend: Arc<dyn HidBackend>) -> Self {
        Self::with_worker_backend_intervals(backend, RESCAN_INTERVAL, BLE_KEEPALIVE_INTERVAL)
    }

    fn with_worker_backend_intervals(
        backend: Arc<dyn HidBackend>,
        rescan_interval: Duration,
        ble_keepalive_interval: Duration,
    ) -> Self {
        Self {
            driver: Sc26Driver::Async {
                backend,
                worker: None,
                scanning: false,
                epoch: 0,
                rescan_interval,
                ble_keepalive_interval,
                staged_events: VecDeque::new(),
                pending_reports: VecDeque::new(),
            },
            controllers: Vec::new(),
            paused: Vec::new(),
            open_failures: OpenFailureTracker::default(),
            permission_notice: None,
            last_scan: None,
            sdl_taken: [false; MAX_PADS],
            one_player: false,
            limit: MAX_PADS as u8,
            forced_ctype: CTYPE_UNKNOWN,
        }
    }

    /// Takes a one-time notice when macOS denied raw HID access to a physical SC26 controller
    /// due to missing Input Monitoring permission (`nightjar#336`).
    pub fn take_permission_notice(&mut self) -> Option<String> {
        self.permission_notice.take()
    }

    /// Sets the active stream's forced controller type override (`LI_CTYPE_*` or `0` for default
    /// `LI_CTYPE_STEAM`).
    pub fn set_forced_ctype(&mut self, forced_ctype: u8) {
        self.forced_ctype = nightjar_policy::controller::maps::lenient_connect_as(forced_ctype);
    }

    pub fn forced_ctype(&self) -> u8 {
        self.forced_ctype
    }

    /// True when no SC26 HID handles (linked controllers or idle wireless pucks) are open.
    pub fn is_empty(&self) -> bool {
        self.controllers.is_empty()
    }

    /// True when the background `nightjar-sc26` HID worker thread is currently spawned.
    pub fn has_worker(&self) -> bool {
        matches!(
            &self.driver,
            Sc26Driver::Async {
                worker: Some(_),
                ..
            }
        )
    }

    /// Number of currently linked physical SC26 controllers (excludes idle wireless pucks).
    pub fn count(&self) -> usize {
        self.controllers.iter().filter(|c| c.linked).count()
    }

    /// Human-readable names of currently linked physical SC26 controllers (excludes idle wireless pucks).
    pub fn connected_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.controllers
            .iter()
            .filter(|c| c.linked)
            .map(|c| sc26_hid::product_name(c.info.pid))
    }

    /// Total open SC26 HID handles, including idle wireless puck receivers waiting for a controller.
    pub fn open_count(&self) -> usize {
        self.controllers.len()
    }

    pub fn paused_count(&self) -> usize {
        self.paused.len()
    }

    pub fn used_indices(&self) -> impl Iterator<Item = u8> + '_ {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .map(|c| c.index)
    }

    fn update_slot_context(&mut self, sdl_used_indices: &[u8], one_player: bool, limit: u8) {
        let mut taken = [false; MAX_PADS];
        for &slot in sdl_used_indices {
            if let Some(entry) = taken.get_mut(usize::from(slot)) {
                *entry = true;
            }
        }
        self.sdl_taken = taken;
        self.one_player = one_player;
        self.limit = limit.clamp(1, MAX_PADS as u8);
    }

    fn allocate_slot_for(&self, exclude_pos: Option<usize>) -> (u8, u8, bool) {
        let limit = usize::from(self.limit).min(MAX_PADS);
        let mut taken = self.sdl_taken;
        for (pos, c) in self.controllers.iter().enumerate() {
            if Some(pos) == exclude_pos || !c.linked {
                continue;
            }
            if let Some(entry) = taken.get_mut(usize::from(c.index)) {
                *entry = true;
            }
        }
        if self.one_player {
            let index = (0..MAX_PADS)
                .find(|&slot| !taken[slot])
                .map_or(UNASSIGNED_SLOT, |slot| slot as u8);
            return (index, 0, false);
        }
        if let Some(slot) = (0..limit).find(|&slot| !taken[slot]) {
            let slot = slot as u8;
            return (slot, slot, false);
        }
        let local_index = (limit..MAX_PADS)
            .find(|&slot| !taken[slot])
            .map_or(UNASSIGNED_SLOT, |slot| slot as u8);
        (local_index, local_index, true)
    }

    fn link_controller(
        &mut self,
        pos: usize,
        attributes: Option<AttributesBuilder>,
        drained: &mut Sc26Drained,
    ) {
        let Some(current) = self.controllers.get(pos) else {
            return;
        };
        if current.linked {
            if let Some(attrs) = attributes
                && attrs.build().valid_mask != 0
            {
                self.controllers[pos].attributes = attrs;
            }
            return;
        }
        let (index, sent_as, refused) = self.allocate_slot_for(Some(pos));
        let c = &mut self.controllers[pos];
        c.linked = true;
        c.index = index;
        c.sent_as = sent_as;
        c.refused = refused;
        c.announced = false;
        c.needs_probe = false;
        if let Some(attrs) = attributes
            && attrs.build().valid_mask != 0
        {
            c.attributes = attrs;
        }
        c.trackpads = TrackpadTracker::default();
        c.last_input = InputReport::default();
        c.last_battery = None;
        c.accel_rate_hz = 0;
        c.gyro_rate_hz = 0;
        c.last_accel_at = None;
        c.last_gyro_at = None;
        c.imu_enabled = false;
        c.prev_local_buttons = 0;
        c.prev_local_axes = [0; 4];
        c.chord = Sc26ChordState::default();
        drained.linked_any = true;
    }

    fn unlink_controller(&mut self, pos: usize, drained: &mut Sc26Drained) {
        let Some(c) = self.controllers.get_mut(pos) else {
            return;
        };
        if !c.linked {
            return;
        }
        if usize::from(c.index) < MAX_PADS {
            drained
                .local_events
                .push(synth_removed_event(sc26_joystick_id(c.index)));
        }
        if !c.refused && c.announced {
            drained
                .cancelled_touches
                .extend(c.take_cancelled_contacts());
            drained.removed_slots.push(c.sent_as);
        }
        c.linked = false;
        c.index = UNASSIGNED_SLOT;
        c.sent_as = UNASSIGNED_SLOT;
        c.refused = false;
        c.announced = false;
        c.needs_probe = false;
        c.attributes = AttributesBuilder::for_pid(0, c.info.pid).unwrap_or_default();
        c.trackpads = TrackpadTracker::default();
        c.last_input = InputReport::default();
        c.last_battery = None;
        c.accel_rate_hz = 0;
        c.gyro_rate_hz = 0;
        c.last_accel_at = None;
        c.last_gyro_at = None;
        c.imu_enabled = false;
        c.prev_local_buttons = 0;
        c.prev_local_axes = [0; 4];
        c.chord = Sc26ChordState::default();
    }

    fn drain_sync_controller(
        &mut self,
        idx: usize,
        motion: bool,
        now: Instant,
        drained: &mut Sc26Drained,
    ) -> SyncDrainOutcome {
        let (is_ble, is_puck, linked, pid) = {
            let c = &self.controllers[idx];
            (c.is_ble(), c.is_puck(), c.linked, c.info.pid)
        };
        if linked
            && now.saturating_duration_since(self.controllers[idx].last_keepalive_at)
                >= BLE_KEEPALIVE_INTERVAL
        {
            self.controllers[idx].last_keepalive_at = now;
            let imu_enabled = self.controllers[idx].imu_enabled;
            if let Some(device) = self.controllers[idx].device.as_deref_mut() {
                if is_ble {
                    let _ = device
                        .send_feature_report(&sc26_hid::build_clear_digital_mappings_request());
                    let _ = device.send_feature_report(&sc26_hid::build_link_settings_request(
                        true,
                        imu_enabled,
                    ));
                } else {
                    let _ = device
                        .send_feature_report(&sc26_hid::build_disable_lizard_mode_request());
                }
            }
        }
        let mut buf = [0u8; FEATURE_REPORT_SIZE];
        for _ in 0..MAX_REPORTS_PER_TICK {
            let len = {
                let Some(device) = self.controllers[idx].device.as_deref_mut() else {
                    return SyncDrainOutcome::Alive;
                };
                match device.read_timeout(&mut buf, 0) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => return SyncDrainOutcome::Removed,
                }
            };
            let report = &buf[..len];
            match sc26_hid::decode_wireless_event(report) {
                Some(WirelessEvent::Disconnected) => {
                    if is_puck {
                        self.unlink_controller(idx, drained);
                        continue;
                    }
                    return SyncDrainOutcome::Removed;
                }
                Some(WirelessEvent::Connected) => {
                    if is_puck && !self.controllers[idx].linked {
                        let attrs = self.controllers[idx]
                            .device
                            .as_deref_mut()
                            .map(|dev| init_and_probe(dev, pid));
                        self.link_controller(idx, attrs, drained);
                    }
                    continue;
                }
                None => {}
            }
            if let Some(decoded) = sc26_hid::decode_input_report(report) {
                if is_puck && !self.controllers[idx].linked {
                    let attrs = self.controllers[idx]
                        .device
                        .as_deref_mut()
                        .map(|dev| init_and_probe(dev, pid));
                    self.link_controller(idx, attrs, drained);
                }
                self.controllers[idx].apply_input_report(
                    decoded,
                    motion,
                    now,
                    &mut drained.events,
                    &mut drained.local_events,
                );
            } else if self.controllers[idx].linked
                && len >= BATTERY_REPORT_SIZE
                && report[0] == BATTERY_REPORT_ID
                && let Some(battery) = sc26_hid::decode_battery_report(report)
            {
                self.controllers[idx].apply_battery_report(battery, &mut drained.events);
            }
        }
        SyncDrainOutcome::Alive
    }

    /// Scans for newly attached `28de:1302` / `28de:1304` HID interfaces, skipping any claimed by
    /// USB forwarding in `arbitration`. Returns slots removed if an already-open device vanished.
    pub fn scan(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> Vec<u8> {
        self.scan_ex(arbitration, sdl_used_indices, one_player, limit, force)
            .0
    }

    /// Like [`Self::scan`], also returning removed controller indices (for local synthetic unplug
    /// events) and cancelled trackpad contacts from vanished devices.
    pub(crate) fn scan_ex(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<(u8, sc26_hid::TrackpadEvent)>) {
        match &mut self.driver {
            Sc26Driver::Sync(backend) => {
                let backend = Arc::clone(backend);
                self.scan_ex_sync(
                    backend.as_ref(),
                    arbitration,
                    sdl_used_indices,
                    one_player,
                    limit,
                    force,
                )
            }
            Sc26Driver::Async { .. } => {
                self.scan_ex_async(arbitration, sdl_used_indices, one_player, limit, force)
            }
        }
    }

    fn scan_ex_sync(
        &mut self,
        backend: &dyn HidBackend,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<(u8, sc26_hid::TrackpadEvent)>) {
        self.update_slot_context(sdl_used_indices, one_player, limit);
        let now = Instant::now();
        if !force
            && self
                .last_scan
                .is_some_and(|at| now.duration_since(at) < RESCAN_INTERVAL)
        {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        self.last_scan = Some(now);

        let enumerated = select_sc26_interfaces(backend.enumerate_sc26());
        let present_paths: Vec<&str> = enumerated.iter().map(|d| d.path.as_str()).collect();
        self.open_failures.retain_present(&present_paths);
        self.paused
            .retain(|(path, _)| present_paths.contains(&path.as_str()));

        let mut removed_slots = Vec::new();
        let mut removed_indices = Vec::new();
        let mut cancelled_touches = Vec::new();
        let mut i = 0;
        while i < self.controllers.len() {
            if !present_paths.contains(&self.controllers[i].info.path.as_str()) {
                let mut gone = self.controllers.remove(i);
                if gone.linked && usize::from(gone.index) < MAX_PADS {
                    removed_indices.push(gone.index);
                }
                if gone.linked && !gone.refused && gone.announced {
                    cancelled_touches.extend(gone.take_cancelled_contacts());
                    removed_slots.push(gone.sent_as);
                }
            } else {
                i += 1;
            }
        }

        let forwarded = arbitration.forwarded();
        let generation = arbitration.generation();
        for info in enumerated {
            if self.controllers.iter().any(|c| c.info.path == info.path) {
                continue;
            }
            if self.paused.iter().any(|(path, _)| *path == info.path) {
                continue;
            }
            let identity = PadIdentity {
                vid: info.vid,
                pid: info.pid,
                busid: info.busid.clone(),
                seen: generation,
            };
            if !forwarded.is_empty() {
                let mut open: Vec<(usize, PadIdentity)> = self
                    .controllers
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (i, c.pad_identity()))
                    .collect();
                let candidate_key = open.len();
                open.push((candidate_key, identity.clone()));
                let paused: Vec<(usize, PadIdentity)> = self
                    .paused
                    .iter()
                    .enumerate()
                    .map(|(i, (_, id))| (candidate_key + 1 + i, id.clone()))
                    .collect();
                if usb_arbitration::plan(&open, &paused, &forwarded)
                    .pause
                    .contains(&candidate_key)
                {
                    self.paused.push((info.path, identity));
                    continue;
                }
            }
            let is_puck = sc26_hid::is_sc26_puck(info.vid, info.pid);
            let (index, sent_as, refused) = if is_puck {
                (UNASSIGNED_SLOT, UNASSIGNED_SLOT, false)
            } else {
                let Some(index) = (0..MAX_PADS as u8).find(|slot| {
                    !sdl_used_indices.contains(slot)
                        && !self
                            .controllers
                            .iter()
                            .any(|c| c.linked && c.index == *slot)
                }) else {
                    continue;
                };
                (
                    index,
                    if one_player { 0 } else { index },
                    !one_player && index >= limit,
                )
            };
            let mut device = match backend.open(&info.path) {
                Ok(device) => {
                    self.open_failures.note_opened(&info.path, backend);
                    self.permission_notice = None;
                    device
                }
                Err(error) => {
                    let outcome = self.open_failures.note_failed(&info.path, &error, backend);
                    if outcome.logged {
                        eprintln!(
                            "nightjar: SC26 HID open failed for {}: {error}",
                            info.path
                        );
                    }
                    if outcome.emit_permission_notice {
                        self.permission_notice = Some(macos_input_monitoring_notice());
                    }
                    continue;
                }
            };
            let attributes = if is_puck {
                AttributesBuilder::for_pid(0, info.pid).unwrap_or_default()
            } else {
                init_and_probe(device.as_mut(), info.pid)
            };
            let controller = Sc26Controller {
                info,
                device: Some(device),
                index,
                sent_as,
                linked: !is_puck,
                refused,
                announced: false,
                needs_probe: false,
                seen_generation: generation,
                attributes,
                trackpads: TrackpadTracker::default(),
                last_input: InputReport::default(),
                last_battery: None,
                accel_rate_hz: 0,
                gyro_rate_hz: 0,
                last_accel_at: None,
                last_gyro_at: None,
                last_keepalive_at: now,
                imu_enabled: false,
                prev_local_buttons: 0,
                prev_local_axes: [0; 4],
                chord: Sc26ChordState::default(),
            };
            let pos = self.controllers.len();
            self.controllers.push(controller);
            let mut discarded = Sc26Drained::default();
            match self.drain_sync_controller(pos, false, now, &mut discarded) {
                SyncDrainOutcome::Alive => {
                    let c = &mut self.controllers[pos];
                    if c.linked {
                        c.chord.prev_live_buttons = c.prev_local_buttons;
                    }
                }
                SyncDrainOutcome::Removed => {
                    self.controllers.remove(pos);
                }
            }
        }
        (removed_slots, removed_indices, cancelled_touches)
    }

    fn scan_ex_async(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<(u8, sc26_hid::TrackpadEvent)>) {
        self.update_slot_context(sdl_used_indices, one_player, limit);
        let mut cmds_to_send: Vec<WorkerCmd> = Vec::new();
        let events_to_process: Vec<WorkerEvent> = {
            let Sc26Driver::Async {
                backend,
                worker,
                scanning,
                epoch,
                rescan_interval,
                ble_keepalive_interval,
                staged_events,
                ..
            } = &mut self.driver
            else {
                return (Vec::new(), Vec::new(), Vec::new());
            };
            if worker.is_none() {
                *worker = Sc26Worker::spawn(
                    Arc::clone(backend),
                    arbitration.clone(),
                    *epoch,
                    *rescan_interval,
                    *ble_keepalive_interval,
                );
                *scanning = worker.is_some();
            } else if let Some(w) = worker.as_ref()
                && (!*scanning || force)
            {
                w.send(WorkerCmd::EnsureScanning {
                    arbitration: arbitration.clone(),
                    force_scan: force,
                });
                *scanning = true;
            }
            if let Some(w) = worker.as_ref() {
                w.drain_events(*epoch, staged_events);
            }
            if staged_events.is_empty() {
                return (Vec::new(), Vec::new(), Vec::new());
            }
            staged_events.drain(..).collect()
        };

        let now = Instant::now();
        let forwarded = arbitration.forwarded();
        let mut removed_slots = Vec::new();
        let mut removed_indices = Vec::new();
        let mut cancelled_touches = Vec::new();
        let mut deferred_events = VecDeque::new();
        let mut newly_pending_reports = VecDeque::new();
        let mut defer_rest = false;

        for ev in events_to_process {
            if defer_rest {
                deferred_events.push_back(ev);
                continue;
            }
            match ev {
                WorkerEvent::Opened {
                    epoch,
                    info,
                    attributes,
                    seen_generation,
                    linked,
                    initial_input,
                    initial_battery,
                } => {
                    if self.controllers.iter().any(|c| c.info.path == info.path) {
                        // A preceding `Disconnected` for this path is still buffered in
                        // `pending_reports`; defer this reconnect until after `drain_reports`.
                        deferred_events.push_back(WorkerEvent::Opened {
                            epoch,
                            info,
                            attributes,
                            seen_generation,
                            linked,
                            initial_input,
                            initial_battery,
                        });
                        defer_rest = true;
                        continue;
                    }
                    let identity = PadIdentity {
                        vid: info.vid,
                        pid: info.pid,
                        busid: info.busid.clone(),
                        seen: seen_generation,
                    };
                    if self.paused.iter().any(|(p, _)| *p == info.path) {
                        cmds_to_send.push(WorkerCmd::PausePaths(vec![info.path]));
                        continue;
                    }
                    if !forwarded.is_empty() {
                        let mut open: Vec<(usize, PadIdentity)> = self
                            .controllers
                            .iter()
                            .enumerate()
                            .map(|(i, c)| (i, c.pad_identity()))
                            .collect();
                        let candidate_key = open.len();
                        open.push((candidate_key, identity.clone()));
                        let paused: Vec<(usize, PadIdentity)> = self
                            .paused
                            .iter()
                            .enumerate()
                            .map(|(i, (_, id))| (candidate_key + 1 + i, id.clone()))
                            .collect();
                        if usb_arbitration::plan(&open, &paused, &forwarded)
                            .pause
                            .contains(&candidate_key)
                        {
                            cmds_to_send.push(WorkerCmd::PausePaths(vec![info.path.clone()]));
                            self.paused.push((info.path, identity));
                            continue;
                        }
                    }
                    let (index, sent_as, refused) = if linked {
                        let Some(index) = (0..MAX_PADS as u8).find(|slot| {
                            !sdl_used_indices.contains(slot)
                                && !self
                                    .controllers
                                    .iter()
                                    .any(|c| c.linked && c.index == *slot)
                        }) else {
                            cmds_to_send.push(WorkerCmd::ClosePath(info.path));
                            continue;
                        };
                        (
                            index,
                            if one_player { 0 } else { index },
                            !one_player && index >= limit,
                        )
                    } else {
                        (UNASSIGNED_SLOT, UNASSIGNED_SLOT, false)
                    };
                    let mut controller = Sc26Controller {
                        info,
                        device: None,
                        index,
                        sent_as,
                        linked,
                        refused,
                        announced: false,
                        needs_probe: false,
                        seen_generation,
                        attributes,
                        trackpads: TrackpadTracker::default(),
                        last_input: InputReport::default(),
                        last_battery: if linked { initial_battery } else { None },
                        accel_rate_hz: 0,
                        gyro_rate_hz: 0,
                        last_accel_at: None,
                        last_gyro_at: None,
                        last_keepalive_at: now,
                        imu_enabled: false,
                        prev_local_buttons: 0,
                        prev_local_axes: [0; 4],
                        chord: Sc26ChordState::default(),
                    };
                    if linked && let Some(decoded) = initial_input {
                        let mut discarded = Vec::new();
                        let mut discarded_local = Vec::new();
                        controller.apply_input_report(
                            decoded,
                            false,
                            now,
                            &mut discarded,
                            &mut discarded_local,
                        );
                        controller.chord.prev_live_buttons = controller.prev_local_buttons;
                    }
                    self.permission_notice = None;
                    self.controllers.push(controller);
                }
                WorkerEvent::Linked {
                    path, attributes, ..
                } => {
                    newly_pending_reports.push_back(WorkerReport::Linked { path, attributes });
                }
                WorkerEvent::Unlinked { path, .. } => {
                    newly_pending_reports.push_back(WorkerReport::Unlinked { path });
                }
                WorkerEvent::Probed {
                    path, attributes, ..
                } => {
                    if let Some(c) = self.controllers.iter_mut().find(|c| c.info.path == path) {
                        if attributes.build().valid_mask != 0 {
                            c.attributes = attributes;
                        }
                        c.needs_probe = false;
                    }
                }
                WorkerEvent::Paused { path, identity, .. } => {
                    if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path) {
                        let mut gone = self.controllers.remove(pos);
                        if gone.linked && usize::from(gone.index) < MAX_PADS {
                            removed_indices.push(gone.index);
                        }
                        if gone.linked && !gone.refused && gone.announced {
                            cancelled_touches.extend(gone.take_cancelled_contacts());
                            removed_slots.push(gone.sent_as);
                        }
                    }
                    if !self.paused.iter().any(|(p, _)| *p == path) {
                        self.paused.push((path, identity));
                    }
                }
                WorkerEvent::Unpaused { path, .. } => {
                    self.paused.retain(|(p, _)| *p != path);
                }
                WorkerEvent::Vanished { path, .. } => {
                    let has_buffered = newly_pending_reports
                        .iter()
                        .any(|r: &WorkerReport| r.path() == path)
                        || matches!(
                            &self.driver,
                            Sc26Driver::Async { pending_reports, .. }
                                if pending_reports.iter().any(|r| r.path() == path)
                        );
                    if has_buffered {
                        newly_pending_reports.push_back(WorkerReport::Disconnected { path });
                    } else if let Some(pos) =
                        self.controllers.iter().position(|c| c.info.path == path)
                    {
                        let mut gone = self.controllers.remove(pos);
                        if gone.linked && usize::from(gone.index) < MAX_PADS {
                            removed_indices.push(gone.index);
                        }
                        if gone.linked && !gone.refused && gone.announced {
                            cancelled_touches.extend(gone.take_cancelled_contacts());
                            removed_slots.push(gone.sent_as);
                        }
                    }
                }
                WorkerEvent::Input {
                    path, decoded, at, ..
                } => {
                    newly_pending_reports.push_back(WorkerReport::Input { path, decoded, at });
                }
                WorkerEvent::Battery { path, battery, .. } => {
                    newly_pending_reports.push_back(WorkerReport::Battery { path, battery });
                }
                WorkerEvent::Disconnected { path, .. } => {
                    newly_pending_reports.push_back(WorkerReport::Disconnected { path });
                }
                WorkerEvent::PermissionRequired { .. } => {
                    self.permission_notice = Some(macos_input_monitoring_notice());
                }
            }
        }

        if let Sc26Driver::Async {
            worker,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            staged_events.extend(deferred_events);
            pending_reports.extend(newly_pending_reports);
            if let Some(w) = worker.as_ref() {
                for cmd in cmds_to_send {
                    w.send(cmd);
                }
            }
        }
        (removed_slots, removed_indices, cancelled_touches)
    }

    /// Reassigns slots alongside SDL pads when `OnePlayer` or the host controller limit changes.
    pub fn assign_slots(&mut self, sdl_taken: &[bool; MAX_PADS], one_player: bool, limit: u8) {
        self.sdl_taken = *sdl_taken;
        self.one_player = one_player;
        self.limit = limit.clamp(1, MAX_PADS as u8);

        for c in &mut self.controllers {
            if !c.linked {
                c.index = UNASSIGNED_SLOT;
                c.sent_as = UNASSIGNED_SLOT;
                c.refused = false;
                c.announced = false;
            }
        }

        let limit = usize::from(self.limit).min(MAX_PADS);
        if one_player {
            let mut taken = *sdl_taken;
            for c in &self.controllers {
                if !c.linked {
                    continue;
                }
                let idx = usize::from(c.index);
                if idx < MAX_PADS && !taken[idx] {
                    taken[idx] = true;
                }
            }
            for c in &mut self.controllers {
                if !c.linked {
                    continue;
                }
                let idx = usize::from(c.index);
                if idx >= MAX_PADS || sdl_taken[idx] {
                    c.index = (0..MAX_PADS)
                        .find(|&slot| !taken[slot])
                        .map(|slot| {
                            taken[slot] = true;
                            slot as u8
                        })
                        .unwrap_or(UNASSIGNED_SLOT);
                }
                c.sent_as = 0;
                c.refused = false;
            }
            return;
        }
        let mut taken = *sdl_taken;
        for c in &self.controllers {
            if !c.linked {
                continue;
            }
            let idx = usize::from(c.index);
            if idx < MAX_PADS && !sdl_taken[idx] {
                taken[idx] = true;
            }
        }
        for c in &mut self.controllers {
            if !c.linked {
                continue;
            }
            let idx = usize::from(c.index);
            if idx >= limit || sdl_taken[idx] {
                let Some(slot) = (0..limit).find(|&slot| !taken[slot]) else {
                    c.refused = true;
                    c.announced = false;
                    if idx >= MAX_PADS || sdl_taken[idx] {
                        c.index = (limit..MAX_PADS)
                            .find(|&slot| !taken[slot])
                            .map(|slot| {
                                taken[slot] = true;
                                slot as u8
                            })
                            .unwrap_or(UNASSIGNED_SLOT);
                    }
                    c.sent_as = c.index;
                    continue;
                };
                if idx < MAX_PADS && !sdl_taken[idx] {
                    taken[idx] = false;
                }
                c.index = slot as u8;
                c.announced = false;
                taken[slot] = true;
            }
            c.sent_as = c.index;
            c.refused = false;
        }
    }

    pub fn active_mask(&self) -> u16 {
        self.controllers
            .iter()
            .filter(|c| c.linked && !c.refused && usize::from(c.sent_as) < MAX_PADS)
            .fold(0, |m, c| m | (1 << c.sent_as))
    }

    pub fn launch_mask(&self) -> u32 {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .fold(0, |m, c| m | (1 << c.index))
    }

    pub fn launch_controllers(
        &self,
        settings: &crate::config::Settings,
        listed: &mut u16,
    ) -> Vec<String> {
        let players = nightjar_policy::controllers::Controllers::from_saved(
            settings.controllers,
            settings.multi_controller,
        );
        let (_, forced_ctype) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        let (kind, caps, supported_buttons) =
            sc26_arrival_spec(forced_ctype, settings.controller_motion);
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .filter_map(|c| {
                let sent = players.sent_index(c.index)?;
                if *listed & (1 << sent) != 0 {
                    return None;
                }
                *listed |= 1 << sent;
                Some(format!("{sent}:{kind}:{caps}:{supported_buttons}"))
            })
            .collect()
    }

    /// PlayStation bitmask contribution for linked SC26 controllers when `emulated_controller`
    /// overrides them to PlayStation (`psmap`).
    pub fn launch_playstation_mask(&self, settings: &crate::config::Settings) -> u32 {
        let (_, forced_ctype) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        if forced_ctype != CTYPE_PS {
            return 0;
        }
        let players = nightjar_policy::controllers::Controllers::from_saved(
            settings.controllers,
            settings.multi_controller,
        );
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .fold(0, |mask, c| match players.sent_index(c.index) {
                Some(sent) if sent < 16 => mask | (1 << sent),
                _ => mask,
            })
    }

    pub fn has_refused(&self) -> bool {
        self.controllers.iter().any(|c| c.linked && c.refused)
    }

    pub fn refused_count(&self) -> usize {
        self.controllers
            .iter()
            .filter(|c| c.linked && c.refused)
            .count()
    }

    pub fn has_unannounced(&self) -> bool {
        self.controllers
            .iter()
            .any(|c| c.linked && !c.refused && !c.announced)
    }

    /// Runs hardware feature probes for any controller that needs one (e.g. after reconnect
    /// `reset()`) outside the `InputQueue` mutex.
    pub fn probe_needed(&mut self) {
        for c in &mut self.controllers {
            c.probe_if_needed();
        }
    }

    pub fn announce_all(&mut self, active_mask: u16, motion: bool, queue: &mut InputQueue) {
        let forced_ctype = self.forced_ctype;
        for c in &mut self.controllers {
            if c.linked && !c.refused {
                c.announce(active_mask, motion, forced_ctype, queue);
            }
        }
    }

    pub fn announce_new(&mut self, active_mask: u16, motion: bool, queue: &mut InputQueue) {
        let forced_ctype = self.forced_ctype;
        for c in &mut self.controllers {
            if c.linked && !c.announced && !c.refused {
                c.announce(active_mask, motion, forced_ctype, queue);
            }
        }
    }

    /// Drains non-blocking HID reports from all open SC26 controllers outside `InputQueue` locks.
    pub fn drain_reports(&mut self, motion: bool) -> Sc26Drained {
        self.drain_reports_at(motion, Instant::now())
    }

    pub(crate) fn drain_reports_at(&mut self, motion: bool, now: Instant) -> Sc26Drained {
        if let Sc26Driver::Async {
            worker,
            epoch,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            if let Some(w) = worker.as_ref() {
                w.drain_events(*epoch, staged_events);
            }
            while let Some(front) = staged_events.front() {
                match front {
                    WorkerEvent::Linked { .. }
                    | WorkerEvent::Unlinked { .. }
                    | WorkerEvent::Input { .. }
                    | WorkerEvent::Battery { .. }
                    | WorkerEvent::Disconnected { .. } => {
                        match staged_events.pop_front().unwrap() {
                            WorkerEvent::Linked {
                                path, attributes, ..
                            } => {
                                pending_reports.push_back(WorkerReport::Linked { path, attributes })
                            }
                            WorkerEvent::Unlinked { path, .. } => {
                                pending_reports.push_back(WorkerReport::Unlinked { path });
                            }
                            WorkerEvent::Input {
                                path, decoded, at, ..
                            } => {
                                pending_reports.push_back(WorkerReport::Input { path, decoded, at })
                            }
                            WorkerEvent::Battery { path, battery, .. } => {
                                pending_reports.push_back(WorkerReport::Battery { path, battery });
                            }
                            WorkerEvent::Disconnected { path, .. } => {
                                pending_reports.push_back(WorkerReport::Disconnected { path });
                            }
                            _ => unreachable!(),
                        }
                    }
                    _ => break,
                }
            }
            let reports: Vec<WorkerReport> = pending_reports.drain(..).collect();
            let mut drained = Sc26Drained::default();
            for report in reports {
                match report {
                    WorkerReport::Linked { path, attributes } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            self.link_controller(pos, Some(attributes), &mut drained);
                        }
                    }
                    WorkerReport::Unlinked { path } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            self.unlink_controller(pos, &mut drained);
                        }
                    }
                    WorkerReport::Input { path, decoded, at } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            if self.controllers[pos].is_puck() && !self.controllers[pos].linked {
                                self.link_controller(pos, None, &mut drained);
                            }
                            self.controllers[pos].apply_input_report(
                                decoded,
                                motion,
                                at,
                                &mut drained.events,
                                &mut drained.local_events,
                            );
                        }
                    }
                    WorkerReport::Battery { path, battery } => {
                        if let Some(c) = self.controllers.iter_mut().find(|c| c.info.path == path) {
                            c.apply_battery_report(battery, &mut drained.events);
                        }
                    }
                    WorkerReport::Disconnected { path } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            let mut gone = self.controllers.remove(pos);
                            if gone.linked && usize::from(gone.index) < MAX_PADS {
                                drained
                                    .local_events
                                    .push(synth_removed_event(sc26_joystick_id(gone.index)));
                            }
                            if gone.linked && !gone.refused && gone.announced {
                                drained
                                    .cancelled_touches
                                    .extend(gone.take_cancelled_contacts());
                                drained.removed_slots.push(gone.sent_as);
                            }
                        }
                    }
                }
            }
            return drained;
        }

        let mut drained = Sc26Drained::default();
        let mut i = 0;
        while i < self.controllers.len() {
            match self.drain_sync_controller(i, motion, now, &mut drained) {
                SyncDrainOutcome::Alive => i += 1,
                SyncDrainOutcome::Removed => {
                    let mut gone = self.controllers.remove(i);
                    if gone.linked && usize::from(gone.index) < MAX_PADS {
                        drained
                            .local_events
                            .push(synth_removed_event(sc26_joystick_id(gone.index)));
                    }
                    if gone.linked && !gone.refused && gone.announced {
                        drained
                            .cancelled_touches
                            .extend(gone.take_cancelled_contacts());
                        drained.removed_slots.push(gone.sent_as);
                    }
                }
            }
        }
        drained
    }

    /// Enqueues previously drained SC26 HID events into `queue` with zero HID I/O.
    pub fn flush_drained(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        queue: &mut InputQueue,
    ) -> Vec<u8> {
        Self::flush_drained_mode(drained, active_mask, motion, true, queue)
    }

    /// Enqueues cancelled touches unconditionally and gates live input/battery events on
    /// `send_live`, always returning unplugged slots so disconnect cleanup never strands pads.
    pub fn flush_drained_mode(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        send_live: bool,
        queue: &mut InputQueue,
    ) -> Vec<u8> {
        Self::flush_drained_mode_with(
            drained,
            active_mask,
            motion,
            CTYPE_UNKNOWN,
            send_live,
            queue,
        )
    }

    /// Like [`Self::flush_drained_mode`], applying the stream's `forced_ctype` override to button,
    /// touchpad, and motion filtering.
    pub fn flush_drained_mode_with(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        forced_ctype: u8,
        send_live: bool,
        queue: &mut InputQueue,
    ) -> Vec<u8> {
        for (slot, ev) in drained.cancelled_touches {
            let _ = queue.send_controller_touch(
                slot,
                ev.event,
                ev.touchpad,
                ev.pointer_id,
                0.0,
                0.0,
                0.0,
            );
        }
        if !send_live {
            return drained.removed_slots;
        }
        let (kind, caps, allowed_buttons) = sc26_arrival_spec(forced_ctype, motion);
        let drop_touch_motion = drops_motion_and_touchpad_for(kind);
        let has_identity = queue.controller_identity();
        for ev in drained.events {
            match ev {
                Sc26QueuedEvent::Input {
                    index: _,
                    slot,
                    decoded,
                    touches,
                    send_accel,
                    send_gyro,
                } => {
                    let buttons = sc26_hid::filter_button_flags(
                        kind,
                        caps,
                        decoded.buttons & allowed_buttons,
                        has_identity,
                    );
                    let _ = queue.send_controller(
                        u16::from(slot),
                        active_mask,
                        buttons,
                        decoded.left_trigger,
                        decoded.right_trigger,
                        decoded.left_stick,
                        decoded.right_stick,
                    );
                    if !drop_touch_motion {
                        for touch in touches.into_iter().flatten() {
                            let _ = queue.send_controller_touch(
                                slot,
                                touch.event,
                                touch.touchpad,
                                touch.pointer_id,
                                touch.x,
                                touch.y,
                                touch.pressure,
                            );
                        }
                        if send_accel {
                            let [ax, ay, az] = decoded.accel_ms2;
                            let _ =
                                queue.send_controller_motion(slot, motion_type::ACCEL, ax, ay, az);
                        }
                        if send_gyro {
                            let [gx, gy, gz] = decoded.gyro_dps;
                            let _ =
                                queue.send_controller_motion(slot, motion_type::GYRO, gx, gy, gz);
                        }
                    }
                }
                Sc26QueuedEvent::Battery {
                    slot,
                    state,
                    percentage,
                } => {
                    let _ = queue.send_controller_battery(slot, state, percentage);
                }
            }
        }
        drained.removed_slots
    }

    /// Polls all connected SC26 controllers for HID input/battery reports. Returns any slots whose
    /// HID handle failed (unplugged) so the caller can notify the host.
    pub fn poll_all(
        &mut self,
        queue: Option<&mut InputQueue>,
        active_mask: u16,
        motion: bool,
    ) -> Vec<u8> {
        let drained = self.drain_reports(motion);
        match queue {
            Some(q) => Self::flush_drained_mode_with(
                drained,
                active_mask,
                motion,
                self.forced_ctype,
                true,
                q,
            ),
            None => drained.removed_slots,
        }
    }

    /// Routes host `0x5504` (`SteamHaptic`) directly to matching SC26 hardware via HID output report.
    pub fn handle_haptic(&mut self, haptic: &SteamHaptic) -> bool {
        let Some((buf, len)) = sc26_hid::encode_haptic_output_report(haptic) else {
            return false;
        };
        let mut delivered = false;
        let worker = match &self.driver {
            Sc26Driver::Async { worker, .. } => worker.as_ref(),
            Sc26Driver::Sync(_) => None,
        };
        for c in &mut self.controllers {
            if !c.linked || c.refused || u16::from(c.sent_as) != haptic.controller {
                continue;
            }
            if let Some(device) = c.device.as_deref_mut() {
                if device.write_output(&buf[..len]).is_ok() {
                    delivered = true;
                }
            } else if let Some(w) = worker {
                let mut data = [0u8; FEATURE_REPORT_SIZE];
                data[..len].copy_from_slice(&buf[..len]);
                w.send(WorkerCmd::WriteOutput {
                    path: c.info.path.clone(),
                    data,
                    len,
                });
                delivered = true;
            }
        }
        delivered
    }

    /// Routes host `0x5505` (`SteamSettings`) directly to matching SC26 hardware via HID feature
    /// report, filtering link-owned registers on Bluetooth LE and restoring link settings after
    /// `LOAD_DEFAULT_SETTINGS` (`0x8E`).
    pub fn handle_settings(&mut self, settings: &SteamSettings) -> bool {
        let Some(raw_report) = sc26_hid::encode_settings_feature_report(settings) else {
            return false;
        };
        let filtered_report = sc26_hid::encode_filtered_settings_feature_report(settings);
        let mut delivered = false;
        let worker = match &self.driver {
            Sc26Driver::Async { worker, .. } => worker.as_ref(),
            Sc26Driver::Sync(_) => None,
        };
        for c in &mut self.controllers {
            if !c.linked || c.refused || u16::from(c.sent_as) != settings.controller {
                continue;
            }
            let is_ble = c.is_ble();
            let imu_enabled = c.imu_enabled;
            if let Some(device) = c.device.as_deref_mut() {
                if is_ble {
                    if let Some(report) = filtered_report.as_ref() {
                        if device.send_feature_report(report).is_ok() {
                            delivered = true;
                            if settings.command == STEAM_SETTINGS_LOAD_DEFAULTS {
                                let _ = device.send_feature_report(
                                    &sc26_hid::build_link_settings_request(true, imu_enabled),
                                );
                            }
                        }
                    } else {
                        // All triples in 0x87 were BLE-reserved; cleanly absorbed without hardware write.
                        delivered = true;
                    }
                } else if device.send_feature_report(&raw_report).is_ok() {
                    delivered = true;
                }
            } else if is_ble {
                if let Some(report) = filtered_report {
                    if let Some(w) = worker {
                        w.send(WorkerCmd::SendSettings {
                            path: c.info.path.clone(),
                            report,
                            reapply_ble_link: settings.command == STEAM_SETTINGS_LOAD_DEFAULTS,
                        });
                        delivered = true;
                    }
                } else {
                    delivered = true;
                }
            } else if let Some(w) = worker {
                w.send(WorkerCmd::SendSettings {
                    path: c.info.path.clone(),
                    report: raw_report,
                    reapply_ble_link: false,
                });
                delivered = true;
            }
        }
        delivered
    }

    /// Applies host motion rate updates (`0x5501`) and enables/disables hardware IMU streaming.
    pub fn set_motion(&mut self, index: u16, kind: u8, rate_hz: u16, motion_enabled: bool) {
        let allow_motion =
            motion_enabled && !drops_motion_and_touchpad_for(effective_connect_as(LI_CTYPE_STEAM, self.forced_ctype));
        let effective = if allow_motion { rate_hz } else { 0 };
        let worker = match &self.driver {
            Sc26Driver::Async { worker, .. } => worker.as_ref(),
            Sc26Driver::Sync(_) => None,
        };
        for c in &mut self.controllers {
            if !c.linked || u16::from(c.sent_as) != index {
                continue;
            }
            match kind {
                motion_type::ACCEL => {
                    c.accel_rate_hz = effective;
                    c.last_accel_at = None;
                }
                motion_type::GYRO => {
                    c.gyro_rate_hz = effective;
                    c.last_gyro_at = None;
                }
                _ => continue,
            }
            let want_imu = c.accel_rate_hz != 0 || c.gyro_rate_hz != 0;
            if c.sync_imu(want_imu)
                && c.device.is_none()
                && let Some(w) = worker
            {
                w.send(WorkerCmd::SetImu {
                    path: c.info.path.clone(),
                    enabled: want_imu,
                });
            }
        }
    }

    /// Releases held buttons and cancels trackpad contacts on stream pause or focus loss.
    pub fn release(&mut self, active_mask: u16, queue: &mut InputQueue) {
        for c in &mut self.controllers {
            c.chord.raw_buttons = 0;
            c.chord.back_waiting = false;
            c.chord.guide = Guide::Up;
            c.chord.prev_live_buttons = c.prev_local_buttons;
            if c.linked && !c.refused && c.announced {
                c.cancel_contacts(queue);
                let _ = queue.send_controller(
                    u16::from(c.sent_as),
                    active_mask,
                    0,
                    0,
                    0,
                    (0, 0),
                    (0, 0),
                );
            }
        }
    }

    pub(crate) fn has_synthetic_id(&self, id: SDL_JoystickID) -> bool {
        self.controllers
            .iter()
            .any(|c| c.linked && usize::from(c.index) < MAX_PADS && sc26_joystick_id(c.index) == id)
    }

    pub(crate) fn find_by_synthetic_id(&self, id: SDL_JoystickID) -> Option<&Sc26Controller> {
        self.controllers.iter().find(|c| {
            c.linked && usize::from(c.index) < MAX_PADS && sc26_joystick_id(c.index) == id
        })
    }

    pub(crate) fn find_by_synthetic_id_mut(
        &mut self,
        id: SDL_JoystickID,
    ) -> Option<&mut Sc26Controller> {
        self.controllers.iter_mut().find(|c| {
            c.linked && usize::from(c.index) < MAX_PADS && sc26_joystick_id(c.index) == id
        })
    }

    pub(crate) fn find_by_index_mut(&mut self, index: u8) -> Option<&mut Sc26Controller> {
        self.controllers
            .iter_mut()
            .find(|c| c.linked && c.index == index)
    }

    pub(crate) fn controllers(&self) -> &[Sc26Controller] {
        &self.controllers
    }

    pub(crate) fn controllers_mut(&mut self) -> &mut [Sc26Controller] {
        &mut self.controllers
    }

    pub(crate) fn nav_button_held(&self, id: SDL_JoystickID, button: u8) -> Option<bool> {
        let c = self.find_by_synthetic_id(id)?;
        Some(
            usize::from(button) < BUTTON_MAP.len()
                && (c.prev_local_buttons & (1u32 << button)) != 0,
        )
    }

    pub(crate) fn nav_axis_value(&self, id: SDL_JoystickID, axis: u8) -> Option<i16> {
        let c = self.find_by_synthetic_id(id)?;
        match SDL_GamepadAxis(i32::from(axis)) {
            SDL_GAMEPAD_AXIS_LEFTX => Some(c.prev_local_axes[0]),
            SDL_GAMEPAD_AXIS_LEFTY => Some(c.prev_local_axes[1]),
            SDL_GAMEPAD_AXIS_LEFT_TRIGGER => Some(c.prev_local_axes[2]),
            SDL_GAMEPAD_AXIS_RIGHT_TRIGGER => Some(c.prev_local_axes[3]),
            _ => Some(0),
        }
    }

    /// Sends a controller's current state with an explicit Moonlight button mask (e.g. releasing
    /// a short Guide tap after `GUIDE_TAP`).
    pub(crate) fn send_buttons_override(
        &mut self,
        index: u8,
        active_mask: u16,
        motion: bool,
        buttons_override: u32,
        queue: &mut InputQueue,
    ) {
        let forced_ctype = self.forced_ctype;
        let Some(c) = self.find_by_index_mut(index) else {
            return;
        };
        if c.refused || !c.announced {
            return;
        }
        let (kind, caps, allowed_buttons) = sc26_arrival_spec(forced_ctype, motion);
        let buttons = sc26_hid::filter_button_flags(
            kind,
            caps,
            buttons_override & allowed_buttons,
            queue.controller_identity(),
        );
        let _ = queue.send_controller(
            u16::from(c.sent_as),
            active_mask,
            buttons,
            c.last_input.left_trigger,
            c.last_input.right_trigger,
            c.last_input.left_stick,
            c.last_input.right_stick,
        );
    }

    /// Resets per-stream announcement and IMU state at stream end so reconnects re-probe and
    /// re-send `0x5500_0008`.
    pub fn reset(&mut self) {
        self.forced_ctype = CTYPE_UNKNOWN;
        for c in &mut self.controllers {
            c.announced = false;
            c.needs_probe = c.linked;
            c.accel_rate_hz = 0;
            c.gyro_rate_hz = 0;
            c.last_accel_at = None;
            c.last_gyro_at = None;
            let _ = c.sync_imu(false);
            c.trackpads = TrackpadTracker::default();
        }
        if let Sc26Driver::Async {
            worker: Some(w),
            epoch,
            ..
        } = &self.driver
        {
            w.send(WorkerCmd::Reset { epoch: *epoch });
        }
    }

    /// Yields open SC26 HID handles that match active USB-forwarding claims and resumes paused ones
    /// outside `InputQueue` locks. Returns cancelled trackpad touches and removed slots.
    pub fn arbitrate_hid(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
    ) -> (Vec<(u8, sc26_hid::TrackpadEvent)>, Vec<u8>) {
        let forwarded = arbitration.forwarded();
        let open: Vec<(usize, PadIdentity)> = self
            .controllers
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.pad_identity()))
            .collect();
        let pause_base = open.len();
        let paused: Vec<(usize, PadIdentity)> = self
            .paused
            .iter()
            .enumerate()
            .map(|(i, (_, id))| (pause_base + i, id.clone()))
            .collect();
        let plan = usb_arbitration::plan(&open, &paused, &forwarded);
        let pause_paths: Vec<String> = plan
            .pause
            .into_iter()
            .filter_map(|i| self.controllers.get(i).map(|c| c.info.path.clone()))
            .collect();
        let resume_paths: Vec<String> = plan
            .resume
            .into_iter()
            .filter_map(|i| {
                i.checked_sub(pause_base)
                    .and_then(|idx| self.paused.get(idx))
                    .map(|(p, _)| p.clone())
            })
            .collect();

        let mut cancelled_touches = Vec::new();
        let mut removed = Vec::new();
        for path in &pause_paths {
            if let Some(pos) = self.controllers.iter().position(|c| c.info.path == *path) {
                let mut gone = self.controllers.remove(pos);
                let identity = gone.pad_identity();
                if gone.linked && !gone.refused && gone.announced {
                    cancelled_touches.extend(gone.take_cancelled_contacts());
                    removed.push(gone.sent_as);
                }
                // Drop closes the HID handle immediately in sync mode so USB forwarding can open it.
                drop(gone);
                self.paused.push((path.clone(), identity));
            }
        }

        if let Sc26Driver::Async { worker, .. } = &self.driver {
            if let Some(w) = worker.as_ref() {
                let had_pauses = !pause_paths.is_empty();
                if had_pauses {
                    w.send(WorkerCmd::PausePaths(pause_paths));
                }
                if !resume_paths.is_empty() {
                    for path in &resume_paths {
                        self.paused.retain(|(p, _)| p != path);
                    }
                    w.send(WorkerCmd::ResumePaths {
                        paths: resume_paths,
                        arbitration: arbitration.clone(),
                    });
                }
                // Wait for the worker to apply arbitration against its own `devices` list (and
                // finish any preceding `CloseAll` / `PausePaths`) before `Registry::applied` lets
                // `usbipd-win` / `libusb` open the device, even when `self.controllers` has not
                // yet drained `WorkerEvent::Opened` or `sc26_disabled` was just toggled.
                let wait_ack = had_pauses || !forwarded.is_empty() || arbitration.any_opening();
                if wait_ack {
                    let (tx, rx) = mpsc::sync_channel(1);
                    w.send(WorkerCmd::UpdateArbitration {
                        arbitration: arbitration.clone(),
                        ack: Some(tx),
                    });
                    let _ = rx.recv_timeout(WORKER_PAUSE_ACK_TIMEOUT);
                } else {
                    w.send(WorkerCmd::UpdateArbitration {
                        arbitration: arbitration.clone(),
                        ack: None,
                    });
                }
            } else if !resume_paths.is_empty() {
                for path in &resume_paths {
                    self.paused.retain(|(p, _)| p != path);
                }
            }
            return (cancelled_touches, removed);
        }

        if !resume_paths.is_empty() {
            for path in &resume_paths {
                self.paused.retain(|(p, _)| p != path);
            }
            let _ = self.scan(arbitration, sdl_used_indices, one_player, limit, true);
        }
        (cancelled_touches, removed)
    }

    /// Yields open SC26 HID handles that match active USB-forwarding claims and resumes paused ones
    /// when forwarding ends. Returns removed slots so the host clears them immediately.
    pub fn arbitrate(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        queue: Option<&mut InputQueue>,
    ) -> Vec<u8> {
        let (cancelled_touches, removed) =
            self.arbitrate_hid(arbitration, sdl_used_indices, one_player, limit);
        if let Some(q) = queue {
            for (slot, ev) in cancelled_touches {
                let _ = q.send_controller_touch(
                    slot,
                    ev.event,
                    ev.touchpad,
                    ev.pointer_id,
                    0.0,
                    0.0,
                    0.0,
                );
            }
        }
        removed
    }

    /// Exposes connected SC26 controllers as [`PadEntry`] items for Controller Studio telemetry.
    pub fn pad_entries(&self) -> Vec<PadEntry> {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .map(|c| {
                let raw = c.preview_raw();
                PadEntry {
                    index: c.index,
                    key: c.key(),
                    name: c.name(),
                    brand: PadBrand::Xbox,
                    read_raw: Some(Arc::new(move || raw)),
                }
            })
            .collect()
    }

    /// Closes all active SC26 controllers without blocking the main thread (in worker mode, the
    /// `nightjar-sc26` thread releases handles, restores BLE lizard mode, and parks until re-enabled).
    pub fn close_all(&mut self) {
        self.controllers.clear();
        self.paused.clear();
        self.open_failures.clear();
        self.permission_notice = None;
        if let Sc26Driver::Async {
            worker,
            scanning,
            epoch,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            *epoch = epoch.wrapping_add(1);
            *scanning = false;
            staged_events.clear();
            pending_reports.clear();
            if let Some(w) = worker.as_ref() {
                w.send(WorkerCmd::CloseAll { epoch: *epoch });
            }
        }
    }

    /// Stops and joins the `nightjar-sc26` background worker so all HID handles are closed (and
    /// BLE lizard mode is restored) before `SDL_Quit()` or process exit.
    pub fn shutdown(&mut self) {
        self.controllers.clear();
        self.paused.clear();
        self.open_failures.clear();
        self.permission_notice = None;
        if let Sc26Driver::Async {
            worker,
            scanning,
            epoch,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            *epoch = epoch.wrapping_add(1);
            *scanning = false;
            staged_events.clear();
            pending_reports.clear();
            if let Some(mut w) = worker.take() {
                w.shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use nightjar_core::control::negotiation::{HostCapabilities, feature};
    use nightjar_core::input::packets::magic;
    use nightjar_policy::sc26_hid::{
        ATTR_BOARD_REVISION, ATTR_BOOTLOADER_BUILD_TIME, ATTR_FIRMWARE_BUILD_TIME,
        BATTERY_REPORT_ID, BATTERY_REPORT_SIZE, CHARGE_CHARGING, INPUT_REPORT_ID,
        INPUT_REPORT_SIZE, SC26_PUCK_PRODUCT_ID, SC26_USB_PRODUCT_ID, SETTING_IMU_MODE,
        SETTING_LIZARD_MODE, sc26_btn,
    };
    use rubylight_protocol::controller_identity::ControllerIdentity;
    use rubylight_protocol::steam_controller::{
        LEFT_GRIP_TOUCH_FLAG, LI_CCAP_STEAM_ATTRIBUTES, LI_SCATTR_TRANSPORT_PUCK,
        LI_SCATTR_TRANSPORT_USB, STEAM_SETTINGS_SET_VALUES, SteamAttributes,
    };

    #[derive(Default)]
    struct MockState {
        devices: Vec<HidDeviceInfo>,
        open_count: usize,
        close_count: usize,
        in_reports: VecDeque<Vec<u8>>,
        written_outputs: Vec<Vec<u8>>,
        sent_features: Vec<Vec<u8>>,
        next_feature_reply: Option<[u8; FEATURE_REPORT_SIZE]>,
        fw_build_time: u32,
        unit_serial: &'static str,
    }

    struct MockHidDevice {
        state: Arc<Mutex<MockState>>,
    }

    impl HidDevice for MockHidDevice {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let mut st = self.state.lock().unwrap();
            let Some(pkt) = st.in_reports.pop_front() else {
                return Ok(0);
            };
            let len = pkt.len().min(buf.len());
            buf[..len].copy_from_slice(&pkt[..len]);
            Ok(len)
        }

        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            self.state
                .lock()
                .unwrap()
                .written_outputs
                .push(report.to_vec());
            Ok(report.len())
        }

        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            let mut st = self.state.lock().unwrap();
            st.sent_features.push(report.to_vec());
            if report.len() >= 3 && report[0] == FEATURES_REPORT_ID {
                let mut reply = [0u8; FEATURE_REPORT_SIZE];
                reply[0] = FEATURES_REPORT_ID;
                reply[1] = report[1];
                match report[1] {
                    CMD_GET_ATTRIBUTES_VALUES => {
                        reply[2] = 15;
                        reply[3] = ATTR_FIRMWARE_BUILD_TIME;
                        reply[4..8].copy_from_slice(&st.fw_build_time.to_le_bytes());
                        reply[8] = ATTR_BOOTLOADER_BUILD_TIME;
                        reply[9..13].copy_from_slice(&0x68D2_F92Eu32.to_le_bytes());
                        reply[13] = ATTR_BOARD_REVISION;
                        reply[14..18].copy_from_slice(&74u32.to_le_bytes());
                        st.next_feature_reply = Some(reply);
                    }
                    CMD_GET_DEVICE_INFO => {
                        reply[2] = 41;
                        reply[3] = 0;
                        reply[12..24].copy_from_slice(b"26e1f7ef1955");
                        let serial = st.unit_serial.as_bytes();
                        reply[28..28 + serial.len()].copy_from_slice(serial);
                        st.next_feature_reply = Some(reply);
                    }
                    CMD_GET_STRING_ATTRIBUTE => {
                        let tag = report[3];
                        reply[2] = 20;
                        reply[3] = tag;
                        let text = if tag == STRING_ATTR_BOARD_SERIAL {
                            b"BOARD01".as_slice()
                        } else {
                            st.unit_serial.as_bytes()
                        };
                        reply[4..4 + text.len()].copy_from_slice(text);
                        st.next_feature_reply = Some(reply);
                    }
                    _ => {}
                }
            }
            Ok(report.len())
        }

        fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
            let mut st = self.state.lock().unwrap();
            let Some(reply) = st.next_feature_reply.take() else {
                return Ok(0);
            };
            let len = reply.len().min(buf.len());
            buf[..len].copy_from_slice(&reply[..len]);
            Ok(len)
        }
    }

    impl Drop for MockHidDevice {
        fn drop(&mut self) {
            self.state.lock().unwrap().close_count += 1;
        }
    }

    struct MockBackend(Arc<Mutex<MockState>>);

    impl HidBackend for MockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            self.0
                .lock()
                .unwrap()
                .devices
                .iter()
                .filter(|d| is_sc26_hid_interface(d))
                .cloned()
                .collect()
        }

        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            self.0.lock().unwrap().open_count += 1;
            Ok(Box::new(MockHidDevice {
                state: Arc::clone(&self.0),
            }))
        }
    }

    fn sunshine_queue() -> InputQueue {
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: feature::CONTROLLER_TOUCH_EVENTS,
            ..Default::default()
        };
        let mut q = InputQueue::new(&caps);
        q.set_controller_identity(true);
        let _ = drain(&mut q);
        q
    }

    fn drain(q: &mut InputQueue) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        q.poll(Instant::now(), false, &mut out);
        out.into_iter().map(|p| p.data).collect()
    }

    fn pkt_magic(pkt: &[u8]) -> u32 {
        u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]])
    }

    fn sc26_info(pid: u16, busid: &str) -> HidDeviceInfo {
        HidDeviceInfo {
            path: format!("/dev/hidraw-{pid:04x}"),
            vid: VALVE_VENDOR_ID,
            pid,
            usage_page: HID_VENDOR_USAGE_PAGE,
            interface_number: 2,
            busid: Some(busid.to_owned()),
        }
    }

    #[test]
    fn connects_sends_attributes_before_arrival_and_resends_on_reconnect() {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![
                // Lizard mouse interface must be ignored.
                HidDeviceInfo {
                    path: "/dev/hidraw-mouse".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_USB_PRODUCT_ID,
                    usage_page: 0x0001,
                    interface_number: 0,
                    busid: Some("1-2".into()),
                },
                sc26_info(SC26_USB_PRODUCT_ID, "1-2"),
            ],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "FXA001",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();

        assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
        assert_eq!(mgr.count(), 1);
        let probes_after_scan = state.lock().unwrap().sent_features.len();
        mgr.probe_needed();
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        assert_eq!(
            state.lock().unwrap().sent_features.len(),
            probes_after_scan,
            "initial announce must not duplicate init_and_probe"
        );

        let pkts = drain(&mut q);
        let id = ControllerIdentity::decode(&pkts[0]).expect("controller identity first");
        assert_eq!(
            (id.vendor, id.product),
            (VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID)
        );
        let attrs = SteamAttributes::decode(&pkts[1]).expect("0x5500_0008 before arrival");
        assert_eq!(attrs.controller, 0);
        assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_USB);
        assert_eq!(attrs.firmware_build_time, 0x6A4D_85E3);
        assert_eq!(&attrs.unit_serial[..6], b"FXA001");
        assert_eq!(pkt_magic(&pkts[2]), magic::CONTROLLER_ARRIVAL);
        assert_eq!(pkts[2][8], 0);
        assert_eq!(pkts[2][9], LI_CTYPE_STEAM);
        let caps = u16::from_le_bytes([pkts[2][10], pkts[2][11]]);
        assert_ne!(caps & LI_CCAP_STEAM_ATTRIBUTES, 0);

        // Simulate reconnect: reset marks needs_probe, probe_needed re-queries outside InputQueue lock,
        // and announce_all re-sends updated 0x5500_0008 before arrival.
        mgr.reset();
        state.lock().unwrap().fw_build_time = 0x6B00_0001;
        mgr.probe_needed();
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let reconnected = drain(&mut q);
        let attrs2 = SteamAttributes::decode(&reconnected[1]).expect("reconnect attributes");
        assert_eq!(attrs2.firmware_build_time, 0x6B00_0001);
        assert_eq!(pkt_magic(&reconnected[2]), magic::CONTROLLER_ARRIVAL);
        assert_eq!(reconnected[2][9], LI_CTYPE_STEAM);
    }

    #[test]
    fn streams_input_dual_trackpad_battery_motion_and_forwards_0x5504_0x5505() {
        use nightjar_policy::sc26_hid::{WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_REPORT_ID};

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-3")],
            in_reports: VecDeque::from([vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_CONNECT]]),
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "PUCK99",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();

        mgr.scan(&registry, &[], false, 16, true);
        assert_eq!(mgr.count(), 1);
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let init_pkts = drain(&mut q);
        let attrs = SteamAttributes::decode(&init_pkts[1]).expect("puck attributes");
        assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_PUCK);

        // Enable gyro + accel motion (host 0x5501 at 250 Hz).
        mgr.set_motion(0, motion_type::ACCEL, 250, true);
        mgr.set_motion(0, motion_type::GYRO, 250, true);
        assert!(state.lock().unwrap().sent_features.iter().any(|f| {
            f.len() >= 6
                && f[0] == FEATURES_REPORT_ID
                && f[1] == 0x87
                && f[3] == SETTING_IMU_MODE
                && f[4] == 0x18
        }));

        // Push an input report (left grip touch 0x40_0000 + both trackpads + gyro) and battery report.
        let mut input = vec![0u8; INPUT_REPORT_SIZE];
        input[0] = INPUT_REPORT_ID;
        let bits = sc26_btn::A
            | sc26_btn::LEFT_GRIP_TOUCH
            | sc26_btn::LEFT_PAD_TOUCH
            | sc26_btn::RIGHT_PAD_TOUCH;
        input[2..6].copy_from_slice(&bits.to_le_bytes());
        input[22..24].copy_from_slice(&20000u16.to_le_bytes());
        input[28..30].copy_from_slice(&25000u16.to_le_bytes());
        input[40..42].copy_from_slice(&16384i16.to_le_bytes());

        let mut battery = vec![0u8; BATTERY_REPORT_SIZE];
        battery[0] = BATTERY_REPORT_ID;
        battery[1] = CHARGE_CHARGING;
        battery[2] = 88;
        {
            let mut st = state.lock().unwrap();
            st.in_reports.push_back(input);
            st.in_reports.push_back(battery);
        }

        assert!(
            mgr.poll_all(Some(&mut q), mgr.active_mask(), true)
                .is_empty()
        );
        let pkts = drain(&mut q);
        assert!(pkts.iter().any(|p| {
            if pkt_magic(p) != magic::MULTI_CONTROLLER || p.len() < 34 {
                return false;
            }
            let lo = u16::from_le_bytes([p[16], p[17]]) as u32;
            let hi = u16::from_le_bytes([p[30], p[31]]) as u32;
            ((hi << 16) | lo) & LEFT_GRIP_TOUCH_FLAG != 0
        }));
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[9] == 1 && p[11] == 0)
        );
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[9] == 1 && p[11] == 1)
        );
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_MOTION && p[9] == motion_type::GYRO)
        );
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_BATTERY && p[9] == 3 && p[10] == 88)
        );

        // Forward 0x5504 haptic and 0x5505 settings back to hardware.
        let haptic = SteamHaptic::new(0, &[0x82, 0, 2, 0xFA]).unwrap();
        assert!(mgr.handle_haptic(&haptic));
        let settings =
            SteamSettings::new(0, STEAM_SETTINGS_SET_VALUES, &[[SETTING_LIZARD_MODE, 0, 0]])
                .unwrap();
        assert!(mgr.handle_settings(&settings));

        let st = state.lock().unwrap();
        assert_eq!(
            st.written_outputs.last().map(Vec::as_slice),
            Some([0x82, 0, 2, 0xFA].as_slice())
        );
        assert!(
            st.sent_features
                .last()
                .is_some_and(|f| f[0] == 0x01 && f[1] == 0x87 && f[2] == 3)
        );
    }

    #[test]
    fn yields_hid_handle_on_usb_forward_claim_and_resumes_with_fresh_attributes() {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-4")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "FXA777",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();

        mgr.scan(&registry, &[], false, 16, true);
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let _ = drain(&mut q);
        assert_eq!(state.lock().unwrap().open_count, 1);
        assert_eq!(state.lock().unwrap().close_count, 0);

        // Claim for USB forwarding: HID handle closes immediately and slot 0 is reported removed.
        let owner = registry.owner();
        let claim = registry.claim(
            owner,
            usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-4"),
        );
        let removed = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
        assert_eq!(removed, vec![0]);
        assert_eq!(mgr.count(), 0);
        assert_eq!(mgr.paused_count(), 1);
        assert_eq!(state.lock().unwrap().close_count, 1);

        // Release USB forwarding (detach / stream end): resumes HID and re-sends 0x5500_0008 + arrival.
        drop(claim);
        let removed = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
        assert!(removed.is_empty());
        assert_eq!(mgr.count(), 1);
        assert_eq!(mgr.paused_count(), 0);
        assert_eq!(state.lock().unwrap().open_count, 2);

        mgr.announce_new(mgr.active_mask(), true, &mut q);
        let resumed = drain(&mut q);
        assert!(
            resumed
                .iter()
                .any(|p| SteamAttributes::decode(p).is_ok_and(|a| a.controller == 0))
        );
        assert!(
            resumed
                .iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL && p[9] == LI_CTYPE_STEAM)
        );
    }

    #[test]
    fn linux_usage_page_zero_deduplicates_and_unannounced_vanish_emits_no_removal() {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![
                // Boot mouse & keyboard interfaces with usage_page == 0 must be ignored.
                HidDeviceInfo {
                    path: "/dev/hidraw0".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_USB_PRODUCT_ID,
                    usage_page: 0,
                    interface_number: 0,
                    busid: Some("1-5".into()),
                },
                HidDeviceInfo {
                    path: "/dev/hidraw1".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_USB_PRODUCT_ID,
                    usage_page: 0,
                    interface_number: 1,
                    busid: Some("1-5".into()),
                },
                // Two vendor interfaces on the same physical device collapse to one controller slot.
                HidDeviceInfo {
                    path: "/dev/hidraw2".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_USB_PRODUCT_ID,
                    usage_page: 0,
                    interface_number: 2,
                    busid: Some("1-5".into()),
                },
                HidDeviceInfo {
                    path: "/dev/hidraw3".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_USB_PRODUCT_ID,
                    usage_page: 0,
                    interface_number: 3,
                    busid: Some("1-5".into()),
                },
            ],
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
        assert_eq!(
            mgr.count(),
            1,
            "only one slot for multi-interface Linux pad"
        );

        // Unplugging before announcement must not emit a bogus removal slot.
        state.lock().unwrap().devices.clear();
        assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
        assert_eq!(mgr.count(), 0);
    }

    #[test]
    fn skips_empty_attributes_probe_and_paces_motion_below_250hz() {
        struct EmptyProbeBackend(Arc<Mutex<MockState>>);
        struct EmptyProbeDev(Arc<Mutex<MockState>>);
        impl HidDevice for EmptyProbeDev {
            fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
                let mut st = self.0.lock().unwrap();
                let Some(pkt) = st.in_reports.pop_front() else {
                    return Ok(0);
                };
                let n = pkt.len().min(buf.len());
                buf[..n].copy_from_slice(&pkt[..n]);
                Ok(n)
            }
            fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
                Err("probe unavailable".into())
            }
        }
        impl HidBackend for EmptyProbeBackend {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                self.0.lock().unwrap().devices.clone()
            }
            fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
                Ok(Box::new(EmptyProbeDev(Arc::clone(&self.0))))
            }
        }

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-6")],
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(EmptyProbeBackend(state.clone())));
        let mut q = sunshine_queue();

        mgr.scan(&registry, &[], false, 16, true);
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let init = drain(&mut q);
        assert!(
            init.iter().all(|p| pkt_magic(p) != magic::STEAM_ATTRIBUTES),
            "empty probe (valid_mask == 0) must not emit 0x5500_0008"
        );
        assert!(
            init.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
        );

        // Request 100 Hz gyro (10 ms interval): three reports spaced 4 ms apart emit twice (t=0, t=12ms).
        mgr.set_motion(0, motion_type::GYRO, 100, true);
        let mut report = vec![0u8; INPUT_REPORT_SIZE];
        report[0] = INPUT_REPORT_ID;
        report[40..42].copy_from_slice(&16384i16.to_le_bytes());
        let t0 = Instant::now();
        let mut gyro_count = 0usize;
        for step in [0u64, 4, 8, 12] {
            state.lock().unwrap().in_reports.push_back(report.clone());
            let drained = mgr.drain_reports_at(true, t0 + Duration::from_millis(step));
            Sc26Manager::flush_drained(drained, mgr.active_mask(), true, &mut q);
            gyro_count += drain(&mut q)
                .iter()
                .filter(|p| pkt_magic(p) == magic::CONTROLLER_MOTION && p[9] == motion_type::GYRO)
                .count();
        }
        assert_eq!(
            gyro_count, 2,
            "100 Hz pacing must throttle 4 ms HID cadence"
        );
    }

    #[test]
    fn ble_enumerates_streams_0x45_0x47_keepalive_filters_settings_and_restores_lizard_on_close() {
        use nightjar_policy::sc26_hid::{
            CMD_CLEAR_DIGITAL_MAPPINGS, CMD_SET_DEFAULT_DIGITAL_MAPPINGS,
            INPUT_REPORT_TIMESTAMPED_ID, INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE,
            SC26_BLE_PRODUCT_ID, SETTING_STEAM_WATCHDOG_ENABLE, WIRELESS_EVENT_DISCONNECT,
            WIRELESS_EVENT_REPORT_ID,
        };
        use rubylight_protocol::steam_controller::{
            LI_SCATTR_TRANSPORT_BLE, STEAM_SETTINGS_LOAD_DEFAULTS,
        };

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![
                // Lizard keyboard/mouse collection on Windows must be ignored; on macOS,
                // BLE 28de:1303 exposes a single IOHIDUserDevice with primary usage page
                // 0x0001 (nightjar#324, covered by `macos_ble_hid_enumeration_accepts_primary_usage_page_0x0001`).
                #[cfg(not(target_os = "macos"))]
                HidDeviceInfo {
                    path: "ble://kbd".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_BLE_PRODUCT_ID,
                    usage_page: 0x0001,
                    interface_number: -1,
                    busid: None,
                },
                // Duplicate collection on Linux hidraw path collapses to the 0xFF00 entry.
                HidDeviceInfo {
                    path: "/dev/hidraw-ble0".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_BLE_PRODUCT_ID,
                    usage_page: 0,
                    interface_number: -1,
                    busid: None,
                },
                HidDeviceInfo {
                    path: "/dev/hidraw-ble0".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_BLE_PRODUCT_ID,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: -1,
                    busid: None,
                },
            ],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "BLE001",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();

        assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
        assert_eq!(
            mgr.count(),
            1,
            "BLE collections on one path collapse to one slot"
        );
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let init_pkts = drain(&mut q);
        let id = ControllerIdentity::decode(&init_pkts[0]).expect("BLE identity");
        assert_eq!(
            (id.vendor, id.product),
            (VALVE_VENDOR_ID, SC26_BLE_PRODUCT_ID)
        );
        let attrs = SteamAttributes::decode(&init_pkts[1]).expect("BLE 0x5500_0008");
        assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_BLE);
        assert_eq!(&attrs.unit_serial[..6], b"BLE001");

        // Feed a 46-byte 0x45 report and a 46-byte 0x47 timestamped report.
        let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = INPUT_REPORT_WIRELESS_ID;
        r45[2..6].copy_from_slice(&(sc26_btn::A | sc26_btn::LEFT_PAD_TOUCH).to_le_bytes());
        r45[22..24].copy_from_slice(&20000u16.to_le_bytes());
        let mut r47 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        r47[0] = INPUT_REPORT_TIMESTAMPED_ID;
        r47[2..6].copy_from_slice(&(sc26_btn::B | sc26_btn::RIGHT_PAD_TOUCH).to_le_bytes());
        r47[30..32].copy_from_slice(&22000u16.to_le_bytes());
        {
            let mut st = state.lock().unwrap();
            st.in_reports.push_back(r45);
            st.in_reports.push_back(r47);
        }
        let t0 = Instant::now();
        let drained = mgr.drain_reports_at(true, t0);
        assert_eq!(drained.events.len(), 2);
        Sc26Manager::flush_drained(drained, mgr.active_mask(), true, &mut q);
        let pkts = drain(&mut q);
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[11] == 0)
        );
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[11] == 1)
        );

        // 1 s later, keep-alive refreshes clear-mappings + lizard=0 without disabling watchdog 71.
        let before_ka = state.lock().unwrap().sent_features.len();
        let _ = mgr.drain_reports_at(true, t0 + Duration::from_secs(2));
        {
            let st = state.lock().unwrap();
            let added = &st.sent_features[before_ka..];
            assert!(added.iter().any(|f| f[1] == CMD_CLEAR_DIGITAL_MAPPINGS));
            assert!(added.iter().any(|f| {
                f[1] == STEAM_SETTINGS_SET_VALUES
                    && f[2] == 6
                    && f[3] == SETTING_LIZARD_MODE
                    && f[4] == 0
                    && f[3..3 + usize::from(f[2])]
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .all(|t| t[0] != SETTING_STEAM_WATCHDOG_ENABLE)
            }));
        }

        // Host 0x5505 with only reserved IDs is absorbed without touching hardware.
        let before_res = state.lock().unwrap().sent_features.len();
        let reserved_only = SteamSettings::new(
            0,
            STEAM_SETTINGS_SET_VALUES,
            &[
                [SETTING_LIZARD_MODE, 1, 0],
                [SETTING_STEAM_WATCHDOG_ENABLE, 1, 0],
            ],
        )
        .unwrap();
        assert!(mgr.handle_settings(&reserved_only));
        assert_eq!(state.lock().unwrap().sent_features.len(), before_res);

        // Host 0x5505 with mixed reserved + non-reserved forwards only the non-reserved triple.
        let mixed = SteamSettings::new(
            0,
            STEAM_SETTINGS_SET_VALUES,
            &[[SETTING_LIZARD_MODE, 1, 0], [45, 0x34, 0x12]],
        )
        .unwrap();
        assert!(mgr.handle_settings(&mixed));
        assert!(
            state
                .lock()
                .unwrap()
                .sent_features
                .last()
                .is_some_and(|f| f[1] == STEAM_SETTINGS_SET_VALUES && f[2] == 3 && f[3] == 45)
        );

        // Host 0x8E (load defaults) sends 0x8E then immediately re-applies link settings.
        let defaults = SteamSettings::new(0, STEAM_SETTINGS_LOAD_DEFAULTS, &[]).unwrap();
        assert!(mgr.handle_settings(&defaults));
        {
            let st = state.lock().unwrap();
            let n = st.sent_features.len();
            assert_eq!(st.sent_features[n - 2][1], STEAM_SETTINGS_LOAD_DEFAULTS);
            assert_eq!(st.sent_features[n - 1][1], STEAM_SETTINGS_SET_VALUES);
            assert_eq!(st.sent_features[n - 1][3], SETTING_LIZARD_MODE);
            assert_eq!(st.sent_features[n - 1][4], 0);
        }

        // Wireless disconnect event (0x46, 1) drops the controller and restores lizard mode on Drop.
        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
        let drained = mgr.drain_reports_at(true, t0 + Duration::from_secs(2));
        assert_eq!(drained.removed_slots, vec![0]);
        assert_eq!(mgr.count(), 0);
        let st = state.lock().unwrap();
        assert!(
            st.sent_features
                .iter()
                .any(|f| f[1] == CMD_SET_DEFAULT_DIGITAL_MAPPINGS)
        );
        assert!(st.sent_features.last().is_some_and(|f| {
            f[1] == STEAM_SETTINGS_SET_VALUES
                && f[2] == 9
                && f[3] == SETTING_LIZARD_MODE
                && f[4] == 1
                && f[9] == SETTING_STEAM_WATCHDOG_ENABLE
                && f[10] == 1
        }));
    }

    #[test]
    fn enumerate_filters_non_sc26_valve_and_lizard_before_busid_lookup() {
        use nightjar_policy::sc26_hid::SC26_BLE_PRODUCT_ID;

        let mut found = Vec::new();
        let mut busid_lookups: Vec<String> = Vec::new();
        let candidates: &[(u16, u16, u16, i32, &str)] = &[
            // Non-SC26 Valve devices must never trigger CfgMgr32 / rusb busid scans.
            (
                VALVE_VENDOR_ID,
                0x1205,
                HID_VENDOR_USAGE_PAGE,
                2,
                "steam-deck",
            ),
            (
                VALVE_VENDOR_ID,
                0x11FF,
                HID_VENDOR_USAGE_PAGE,
                0,
                "steam-virtual-pad",
            ),
            (
                VALVE_VENDOR_ID,
                0x1102,
                HID_VENDOR_USAGE_PAGE,
                2,
                "og-steam-controller",
            ),
            (
                VALVE_VENDOR_ID,
                0x1142,
                HID_VENDOR_USAGE_PAGE,
                2,
                "og-sc-dongle",
            ),
            (
                VALVE_VENDOR_ID,
                0x2101,
                HID_VENDOR_USAGE_PAGE,
                0,
                "valve-index",
            ),
            // SC26 lizard mouse/keyboard boot collections must also be rejected before busid lookup.
            (
                VALVE_VENDOR_ID,
                SC26_USB_PRODUCT_ID,
                0x0001,
                0,
                "sc26-lizard-mouse",
            ),
            (
                VALVE_VENDOR_ID,
                SC26_USB_PRODUCT_ID,
                0,
                1,
                "sc26-lizard-kbd",
            ),
            // SC26 BLE vendor interface has no USB busid and skips busid lookup.
            (
                VALVE_VENDOR_ID,
                SC26_BLE_PRODUCT_ID,
                HID_VENDOR_USAGE_PAGE,
                -1,
                "sc26-ble-0",
            ),
            // SC26 USB & Puck vendor interfaces DO resolve busid once; duplicate path is skipped.
            (
                VALVE_VENDOR_ID,
                SC26_USB_PRODUCT_ID,
                HID_VENDOR_USAGE_PAGE,
                2,
                "sc26-usb-0",
            ),
            (
                VALVE_VENDOR_ID,
                SC26_USB_PRODUCT_ID,
                HID_VENDOR_USAGE_PAGE,
                2,
                "sc26-usb-0",
            ),
            (VALVE_VENDOR_ID, SC26_PUCK_PRODUCT_ID, 0, 2, "sc26-puck-0"),
        ];

        for &(vid, pid, usage_page, iface, path) in candidates {
            collect_sc26_candidate(
                &mut found,
                vid,
                pid,
                usage_page,
                iface,
                || Some(path.to_owned()),
                |p| {
                    busid_lookups.push(p.to_owned());
                    Some(format!("bus:{p}"))
                },
            );
        }

        assert_eq!(
            busid_lookups,
            vec!["sc26-usb-0".to_owned(), "sc26-puck-0".to_owned()],
            "only unique USB/puck SC26 vendor interfaces may invoke busid_of_path"
        );
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].path, "sc26-ble-0");
        assert_eq!(found[0].busid, None);
        assert_eq!(found[1].path, "sc26-usb-0");
        assert_eq!(found[1].busid.as_deref(), Some("bus:sc26-usb-0"));
        assert_eq!(found[2].path, "sc26-puck-0");
        assert_eq!(found[2].busid.as_deref(), Some("bus:sc26-puck-0"));
    }

    #[test]
    fn worker_runs_hid_io_keepalive_arbitration_and_ble_drop_off_main_thread() {
        use nightjar_policy::sc26_hid::{
            CMD_CLEAR_DIGITAL_MAPPINGS, CMD_SET_DEFAULT_DIGITAL_MAPPINGS, INPUT_REPORT_WIRELESS_ID,
            INPUT_REPORT_WIRELESS_SIZE, SC26_BLE_PRODUCT_ID,
        };
        use std::thread::ThreadId;

        #[derive(Default)]
        struct WorkerMockState {
            devices: Vec<HidDeviceInfo>,
            in_reports: VecDeque<Vec<u8>>,
            written_outputs: Vec<Vec<u8>>,
            sent_features: Vec<Vec<u8>>,
            next_feature_reply: Option<[u8; FEATURE_REPORT_SIZE]>,
            io_threads: Vec<(ThreadId, Option<String>)>,
            open_count: usize,
            close_count: usize,
        }

        impl WorkerMockState {
            fn note_thread(&mut self) {
                let cur = std::thread::current();
                self.io_threads
                    .push((cur.id(), cur.name().map(str::to_owned)));
            }
        }

        struct WorkerMockDev(Arc<Mutex<WorkerMockState>>);
        impl HidDevice for WorkerMockDev {
            fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                let Some(pkt) = st.in_reports.pop_front() else {
                    return Ok(0);
                };
                let len = pkt.len().min(buf.len());
                buf[..len].copy_from_slice(&pkt[..len]);
                Ok(len)
            }
            fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                st.written_outputs.push(report.to_vec());
                Ok(report.len())
            }
            fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                st.sent_features.push(report.to_vec());
                if report.len() >= 3
                    && report[0] == FEATURES_REPORT_ID
                    && report[1] == CMD_GET_ATTRIBUTES_VALUES
                {
                    let mut reply = [0u8; FEATURE_REPORT_SIZE];
                    reply[0] = FEATURES_REPORT_ID;
                    reply[1] = CMD_GET_ATTRIBUTES_VALUES;
                    reply[2] = 5;
                    reply[3] = ATTR_FIRMWARE_BUILD_TIME;
                    reply[4..8].copy_from_slice(&0x6A4D_85E3u32.to_le_bytes());
                    st.next_feature_reply = Some(reply);
                }
                Ok(report.len())
            }
            fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                let Some(reply) = st.next_feature_reply.take() else {
                    return Ok(0);
                };
                let len = reply.len().min(buf.len());
                buf[..len].copy_from_slice(&reply[..len]);
                Ok(len)
            }
        }
        impl Drop for WorkerMockDev {
            fn drop(&mut self) {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                st.close_count += 1;
            }
        }

        struct WorkerMockBackend(Arc<Mutex<WorkerMockState>>);
        impl HidBackend for WorkerMockBackend {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                st.devices.clone()
            }
            fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
                let mut st = self.0.lock().unwrap();
                st.note_thread();
                st.open_count += 1;
                Ok(Box::new(WorkerMockDev(Arc::clone(&self.0))))
            }
        }

        let main_tid = std::thread::current().id();
        let state = Arc::new(Mutex::new(WorkerMockState {
            devices: vec![
                sc26_info(SC26_USB_PRODUCT_ID, "1-8"),
                HidDeviceInfo {
                    path: "ble://sc26-0".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_BLE_PRODUCT_ID,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: -1,
                    busid: None,
                },
            ],
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_worker_backend_intervals(
            Arc::new(WorkerMockBackend(Arc::clone(&state))),
            Duration::from_millis(20),
            Duration::from_millis(25),
        );
        let mut q = sunshine_queue();

        // Wait for async discovery + init_and_probe on the `nightjar-sc26` thread.
        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() < 2 {
            assert!(
                Instant::now() < deadline,
                "worker did not open both SC26 devices in time"
            );
            let _ = mgr.scan(&registry, &[], false, 16, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let init_pkts = drain(&mut q);
        assert!(
            init_pkts
                .iter()
                .any(|p| SteamAttributes::decode(p)
                    .is_ok_and(|a| a.firmware_build_time == 0x6A4D_85E3)),
            "probed attributes must arrive from the background worker"
        );

        // Queue a BLE wireless report and wait for worker delivery + keep-alive.
        let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = INPUT_REPORT_WIRELESS_ID;
        r45[2..6].copy_from_slice(&sc26_btn::A.to_le_bytes());
        state.lock().unwrap().in_reports.push_back(r45);

        let mut got_input = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !got_input {
            assert!(
                Instant::now() < deadline,
                "worker did not deliver input report"
            );
            let drained = mgr.drain_reports(true);
            got_input = !drained.events.is_empty();
            std::thread::sleep(Duration::from_millis(5));
        }

        // Send haptic output report asynchronously off main thread.
        let haptic = SteamHaptic::new(0, &[0x82, 0, 2, 0xFA]).unwrap();
        assert!(mgr.handle_haptic(&haptic));
        let deadline = Instant::now() + Duration::from_secs(2);
        while state
            .lock()
            .unwrap()
            .written_outputs
            .iter()
            .all(|w| w.as_slice() != [0x82, 0, 2, 0xFA])
        {
            assert!(
                Instant::now() < deadline,
                "worker did not write haptic output"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // Wait for at least one periodic BLE keep-alive on the worker thread.
        let ka_before = state
            .lock()
            .unwrap()
            .sent_features
            .iter()
            .filter(|f| f.get(1) == Some(&CMD_CLEAR_DIGITAL_MAPPINGS))
            .count();
        let deadline = Instant::now() + Duration::from_secs(2);
        while state
            .lock()
            .unwrap()
            .sent_features
            .iter()
            .filter(|f| f.get(1) == Some(&CMD_CLEAR_DIGITAL_MAPPINGS))
            .count()
            <= ka_before
        {
            assert!(
                Instant::now() < deadline,
                "BLE keep-alive did not run on worker thread"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // USB forwarding arbitration synchronously closes the claimed USB handle on the worker.
        let claim = registry.claim(
            registry.owner(),
            usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-8"),
        );
        let close_before = state.lock().unwrap().close_count;
        let removed = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
        assert_eq!(removed, vec![0]);
        assert_eq!(
            state.lock().unwrap().close_count,
            close_before + 1,
            "arbitrate must wait for worker to close paused USB handle before Registry::applied"
        );
        drop(claim);
        let _ = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() < 2 {
            assert!(
                Instant::now() < deadline,
                "resumed USB SC26 did not reopen asynchronously"
            );
            let _ = mgr.scan(&registry, &[], false, 16, false);
            std::thread::sleep(Duration::from_millis(5));
        }

        // Shutdown joins worker and restores BLE lizard mode on the worker thread.
        mgr.shutdown();
        let st = state.lock().unwrap();
        assert!(
            st.sent_features
                .iter()
                .any(|f| f.get(1) == Some(&CMD_SET_DEFAULT_DIGITAL_MAPPINGS)),
            "BLE lizard restore must run on worker shutdown"
        );
        assert!(!st.io_threads.is_empty());
        assert!(
            st.io_threads
                .iter()
                .all(|(tid, name)| *tid != main_tid && name.as_deref() == Some("nightjar-sc26")),
            "every HID operation must execute exclusively on the `nightjar-sc26` worker thread"
        );
    }

    #[test]
    fn worker_arbitrate_closes_undrained_opened_handle_synchronously_before_applied() {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-9")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "FXA909",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_worker_backend_intervals(
            Arc::new(MockBackend(Arc::clone(&state))),
            Duration::from_millis(15),
            Duration::from_secs(60),
        );

        // Spawn the worker with a single scan, then wait for the worker to open the HID handle
        // WITHOUT draining `WorkerEvent::Opened` into `mgr.controllers` (`mgr.count() == 0`).
        let _ = mgr.scan(&registry, &[], false, 16, false);
        let deadline = Instant::now() + Duration::from_secs(2);
        while state.lock().unwrap().open_count < 1 {
            assert!(
                Instant::now() < deadline,
                "worker did not open SC26 handle in time"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            mgr.count(),
            0,
            "Opened event must still be undrained on main thread"
        );
        assert_eq!(state.lock().unwrap().close_count, 0);

        // Claim the SC26 for USB forwarding and run `arbitrate_hid`: the worker MUST close the
        // undrained handle synchronously before `arbitrate_hid` returns (before `Registry::applied`).
        let claim = registry.claim(
            registry.owner(),
            usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-9"),
        );
        let _ = mgr.arbitrate_hid(&registry, &[], false, 16);
        assert_eq!(
            state.lock().unwrap().close_count,
            1,
            "UpdateArbitration ack must close undrained worker HID handle before Registry::applied"
        );
        assert_eq!(mgr.count(), 0);

        // Release the claim BEFORE draining the earlier `Opened`/`Paused` events, arbitrate again,
        // and ensure the worker cleanly unpauses & reopens with no zombie/duplicate controller.
        drop(claim);
        let _ = mgr.arbitrate_hid(&registry, &[], false, 16);
        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() != 1 || state.lock().unwrap().open_count < 2 {
            assert!(
                Instant::now() < deadline,
                "worker did not reopen SC26 after releasing claim (count={}, opens={})",
                mgr.count(),
                state.lock().unwrap().open_count
            );
            let _ = mgr.scan(&registry, &[], false, 16, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(mgr.count(), 1);
        assert_eq!(mgr.paused_count(), 0);
        mgr.shutdown();
    }

    #[test]
    fn linux_hidraw_uevent_and_ioctl_helpers_parse_sc26_entries() {
        let uevent =
            "DRIVER=hid-generic\nHID_ID=0003:000028DE:00001302\nHID_NAME=Steam Controller\n";
        assert_eq!(
            parse_hid_id_uevent(uevent),
            Some((VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID))
        );
        assert_eq!(parse_hid_id_uevent("HID_NAME=NoId\n"), None);
        assert_eq!(parse_hex_interface("02\n"), Some(2));
        assert_eq!(parse_hex_interface("0a"), Some(10));
        assert_eq!(parse_hex_interface(""), None);
        assert_eq!(linux_hidiocsfeature(65), 0xC041_4806);
        assert_eq!(linux_hidiocgfeature(65), 0xC041_4807);
    }

    #[test]
    fn assign_slots_avoids_sdl_collisions_and_enforces_host_limit() {
        let state = Arc::new(Mutex::new(MockState {
            devices: (0..3)
                .map(|i| HidDeviceInfo {
                    path: format!("/dev/hidraw-sc26-{i}"),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_USB_PRODUCT_ID,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: 2,
                    busid: Some(format!("1-{i}")),
                })
                .collect(),
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state)));
        let _ = mgr.scan(&registry, &[], false, 16, false);
        assert_eq!(mgr.count(), 3);
        assert_eq!(mgr.used_indices().collect::<Vec<_>>(), vec![0, 1, 2]);

        // SDL already owns slots 0 and 1; host limit is 4. SC26 controllers at 0 and 1 must move
        // into free slot 3 (slot 2 stays held by SC26 #2), leaving the third refused.
        let mut sdl_taken = [false; MAX_PADS];
        sdl_taken[0] = true;
        sdl_taken[1] = true;
        mgr.assign_slots(&sdl_taken, false, 4);

        let accepted: Vec<u8> = mgr
            .controllers
            .iter()
            .filter(|c| !c.refused)
            .map(|c| c.sent_as)
            .collect();
        assert_eq!(accepted.len(), 2);
        assert!(accepted.contains(&2));
        assert!(accepted.contains(&3));
        assert_eq!(mgr.refused_count(), 1);
        assert_eq!(mgr.active_mask(), (1 << 2) | (1 << 3));

        // Lowering host limit to 2 when SDL holds 0 and 1 refuses all SC26 controllers.
        mgr.assign_slots(&sdl_taken, false, 2);
        assert_eq!(mgr.refused_count(), 3);
        assert_eq!(mgr.active_mask(), 0);
    }

    #[test]
    fn assign_slots_gives_distinct_local_indices_to_multiple_over_limit_refused_pads() {
        use nightjar_policy::sc26_hid::{WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_REPORT_ID};

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![
                HidDeviceInfo {
                    path: "/dev/hidraw-puck-0".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_PUCK_PRODUCT_ID,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: 2,
                    busid: Some("1-20".into()),
                },
                HidDeviceInfo {
                    path: "/dev/hidraw-puck-1".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: SC26_PUCK_PRODUCT_ID,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: 2,
                    busid: Some("1-21".into()),
                },
            ],
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let _ = mgr.scan(&registry, &[], false, 1, false);
        assert_eq!(mgr.open_count(), 2);
        assert_eq!(mgr.count(), 0);

        // SDL already owns slot 0 and host limit is 1, so any linking SC26 is over-limit (refused).
        let mut sdl_taken = [false; MAX_PADS];
        sdl_taken[0] = true;
        mgr.assign_slots(&sdl_taken, false, 1);

        // Link puck #0 first while over-limit -> gets synthetic local index 1.
        mgr.controllers[0].linked = true;
        mgr.assign_slots(&sdl_taken, false, 1);
        assert!(mgr.controllers[0].refused);
        assert_eq!(mgr.controllers[0].index, 1);

        // Link puck #1 while over-limit -> must get a distinct synthetic local index (2), not collide on 1.
        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_CONNECT]);
        mgr.controllers[1].linked = true;
        mgr.assign_slots(&sdl_taken, false, 1);

        assert!(mgr.controllers[0].refused);
        assert!(mgr.controllers[1].refused);
        assert_eq!(mgr.refused_count(), 2);
        assert_eq!(mgr.active_mask(), 0);
        assert_ne!(
            mgr.controllers[0].index, mgr.controllers[1].index,
            "multiple over-limit refused SC26 pads must never collide on synthetic local indices"
        );
        assert_eq!(mgr.controllers[0].index, 1);
        assert_eq!(mgr.controllers[1].index, 2);

        // When SDL releases slot 0, the first refused pad promotes into slot 0 and the second keeps a distinct refused index.
        sdl_taken[0] = false;
        mgr.assign_slots(&sdl_taken, false, 1);
        assert!(!mgr.controllers[0].refused);
        assert_eq!(mgr.controllers[0].index, 0);
        assert!(mgr.controllers[1].refused);
        assert_eq!(mgr.controllers[1].index, 2);
        assert_eq!(mgr.active_mask(), 1 << 0);
    }

    #[test]
    fn idle_puck_stays_open_without_slot_until_controller_links_and_handles_disconnect() {
        use nightjar_policy::sc26_hid::{
            INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE, WIRELESS_EVENT_ALT_REPORT_ID,
            WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_DISCONNECT, WIRELESS_EVENT_REPORT_ID,
        };

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-10")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "PUCK10",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();

        // Idle puck alone: handle stays open, no probes sent, zero slots/masks/arrivals.
        assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
        assert_eq!(mgr.open_count(), 1);
        assert_eq!(mgr.count(), 0);
        assert_eq!(mgr.launch_mask(), 0);
        assert_eq!(mgr.active_mask(), 0);
        assert!(mgr.used_indices().next().is_none());
        assert!(mgr.pad_entries().is_empty());
        assert!(!mgr.has_unannounced());
        assert!(
            state.lock().unwrap().sent_features.is_empty(),
            "idle puck must not send lizard-disable or attribute probes before a controller links"
        );
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        assert!(
            drain(&mut q).is_empty(),
            "idle puck must announce 0 controllers"
        );

        // Stray battery report or disconnect event while idle must keep puck idle and silent.
        let mut batt = vec![0u8; BATTERY_REPORT_SIZE];
        batt[0] = BATTERY_REPORT_ID;
        batt[1] = CHARGE_CHARGING;
        batt[2] = 50;
        {
            let mut st = state.lock().unwrap();
            st.in_reports.push_back(batt);
            st.in_reports
                .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
        }
        let idle_drained = mgr.drain_reports(true);
        assert!(idle_drained.is_empty());
        assert!(!idle_drained.linked_any);
        assert_eq!(mgr.count(), 0);
        assert_eq!(mgr.open_count(), 1);
        assert_eq!(state.lock().unwrap().close_count, 0);

        // Real gamepad already owns slot 0 (`sdl_taken[0] == true`): controller links on the open
        // puck via wireless 0x45 input report -> takes next free slot (slot 1) and probes/announces.
        let mut sdl_taken = [false; MAX_PADS];
        sdl_taken[0] = true;
        mgr.assign_slots(&sdl_taken, false, 16);
        assert_eq!(mgr.active_mask(), 0);

        let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = INPUT_REPORT_WIRELESS_ID;
        r45[2..6].copy_from_slice(&sc26_btn::A.to_le_bytes());
        state.lock().unwrap().in_reports.push_back(r45.clone());
        let linked_drained = mgr.drain_reports(true);
        assert!(linked_drained.linked_any);
        assert_eq!(mgr.count(), 1);
        assert_eq!(mgr.used_indices().collect::<Vec<_>>(), vec![1]);
        assert_eq!(mgr.active_mask(), 1 << 1);
        assert_eq!(mgr.launch_mask(), 1 << 1);
        assert!(mgr.has_unannounced());

        mgr.announce_new(0x3, true, &mut q);
        let announced = drain(&mut q);
        let id = ControllerIdentity::decode(&announced[0]).expect("puck identity");
        assert_eq!(
            (id.controller, id.vendor, id.product),
            (1, VALVE_VENDOR_ID, SC26_PUCK_PRODUCT_ID)
        );
        let attrs = SteamAttributes::decode(&announced[1]).expect("puck attributes on link");
        assert_eq!(attrs.controller, 1);
        assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_PUCK);
        assert_eq!(&attrs.unit_serial[..6], b"PUCK10");
        assert_eq!(pkt_magic(&announced[2]), magic::CONTROLLER_ARRIVAL);
        assert_eq!(announced[2][8], 1);
        assert_eq!(announced[2][9], LI_CTYPE_STEAM);

        // Wireless disconnect event (0x46, 1) unlinks the controller and emits removal for slot 1
        // while keeping the USB puck HID handle open.
        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
        let unlinked = mgr.drain_reports(true);
        assert_eq!(unlinked.removed_slots, vec![1]);
        assert_eq!(mgr.count(), 0);
        assert_eq!(mgr.open_count(), 1, "puck HID handle must stay open");
        assert_eq!(mgr.active_mask(), 0);
        assert_eq!(mgr.launch_mask(), 0);
        assert_eq!(state.lock().unwrap().close_count, 0);

        // Controller powers back on (0x79, 2): re-links, gets next free slot, and announces cleanly.
        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(vec![WIRELESS_EVENT_ALT_REPORT_ID, WIRELESS_EVENT_CONNECT]);
        let relinked = mgr.drain_reports(true);
        assert!(relinked.linked_any);
        assert_eq!(mgr.count(), 1);
        assert_eq!(mgr.active_mask(), 1 << 1);
        assert!(mgr.has_unannounced());
        mgr.announce_new(0x3, true, &mut q);
        let reannounced = drain(&mut q);
        assert!(
            reannounced
                .iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL
                    && p[8] == 1
                    && p[9] == LI_CTYPE_STEAM)
        );
    }

    #[test]
    fn worker_idle_puck_links_on_input_and_unlinks_without_closing_handle() {
        use nightjar_policy::sc26_hid::{
            INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE, WIRELESS_EVENT_DISCONNECT,
            WIRELESS_EVENT_REPORT_ID,
        };

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-11")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "PUCK11",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_worker_backend_intervals(
            Arc::new(MockBackend(Arc::clone(&state))),
            Duration::from_millis(15),
            Duration::from_secs(60),
        );
        let mut q = sunshine_queue();

        // Wait for worker to open the idle puck handle.
        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.open_count() < 1 {
            assert!(Instant::now() < deadline, "worker did not open idle puck");
            let _ = mgr.scan(&registry, &[0], false, 16, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            mgr.count(),
            0,
            "idle puck must not count as a linked controller"
        );
        assert_eq!(mgr.launch_mask(), 0);
        assert_eq!(mgr.active_mask(), 0);
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        assert!(drain(&mut q).is_empty());

        // Deliver a wireless input report: worker probes off main thread and manager assigns slot 1.
        let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = INPUT_REPORT_WIRELESS_ID;
        r45[2..6].copy_from_slice(&sc26_btn::B.to_le_bytes());
        state.lock().unwrap().in_reports.push_back(r45);

        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() < 1 {
            assert!(
                Instant::now() < deadline,
                "puck did not link on input report"
            );
            let _ = mgr.scan(&registry, &[0], false, 16, false);
            let _ = mgr.drain_reports(true);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(mgr.active_mask(), 1 << 1);
        mgr.announce_new(0x3, true, &mut q);
        let pkts = drain(&mut q);
        let attrs = SteamAttributes::decode(&pkts[1]).expect("worker puck attributes");
        assert_eq!(attrs.controller, 1);
        assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_PUCK);

        // Wireless disconnect unlinks while keeping the worker's HID handle open.
        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
        let mut removed = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while removed.is_empty() {
            assert!(
                Instant::now() < deadline,
                "puck did not unlink on 0x46 disconnect"
            );
            let _ = mgr.scan(&registry, &[0], false, 16, false);
            let drained = mgr.drain_reports(true);
            removed.extend(drained.removed_slots);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(removed, vec![1]);
        assert_eq!(mgr.count(), 0);
        assert_eq!(mgr.open_count(), 1);
        assert_eq!(state.lock().unwrap().close_count, 0);

        mgr.shutdown();
    }

    #[test]
    fn emulated_controller_override_retypes_sc26_and_scopes_capabilities() {
        use crate::config::Settings;
        use crate::gamepad_types::{CTYPE_UNKNOWN, CTYPE_XBOX};
        use nightjar_core::input::packets::capability;
        use rubylight_protocol::steam_controller::{
            LI_CCAP_STEAM_ATTRIBUTES, LI_CCAP_STEAM_HAPTIC, LI_CCAP_STEAM_SETTINGS,
        };

        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-2")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "FXA001",
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state)));
        assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());

        // Under "auto", SC26 keeps LI_CTYPE_STEAM and Steam attributes/capabilities.
        let auto = Settings::default();
        let mut listed = 0u16;
        let auto_entries = mgr.launch_controllers(&auto, &mut listed);
        assert_eq!(auto_entries.len(), 1);
        assert_eq!(auto_entries[0].split(':').nth(1).unwrap(), "4");
        assert_eq!(mgr.launch_playstation_mask(&auto), 0);

        // Under Xbox override, SC26 announces as Xbox without SteamAttributes or motion/touchpad caps.
        let xbox = Settings {
            emulated_controller: "vhf_xbox_one".into(),
            ..Settings::default()
        };
        let mut listed = 0u16;
        let xbox_entries = mgr.launch_controllers(&xbox, &mut listed);
        let xbox_parts: Vec<&str> = xbox_entries[0].split(':').collect();
        assert_eq!(xbox_parts[1], "1");
        let xbox_caps: u16 = xbox_parts[2].parse().unwrap();
        assert_eq!(
            xbox_caps
                & (LI_CCAP_STEAM_ATTRIBUTES
                    | LI_CCAP_STEAM_HAPTIC
                    | LI_CCAP_STEAM_SETTINGS
                    | capability::ACCEL
                    | capability::GYRO
                    | capability::TOUCHPAD
                    | capability::DUAL_TOUCHPAD),
            0
        );
        assert_eq!(mgr.launch_playstation_mask(&xbox), 0);

        let mut q = sunshine_queue();
        mgr.set_forced_ctype(CTYPE_XBOX);
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let xbox_pkts = drain(&mut q);
        assert!(
            xbox_pkts.iter().all(|p| SteamAttributes::decode(p).is_err()),
            "non-Steam override must not send SteamAttributes"
        );
        let arrival = xbox_pkts
            .iter()
            .find(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
            .expect("Xbox arrival");
        assert_eq!(arrival[9], CTYPE_XBOX);
        assert_eq!(u16::from_le_bytes([arrival[10], arrival[11]]), xbox_caps);

        // Under PlayStation override, SC26 sets psmap and clears 0x4000 (not a PS speaker) + Steam caps.
        let ps = Settings {
            emulated_controller: "vhf_ds4".into(),
            ..Settings::default()
        };
        let mut listed = 0u16;
        let ps_entries = mgr.launch_controllers(&ps, &mut listed);
        let ps_parts: Vec<&str> = ps_entries[0].split(':').collect();
        assert_eq!(ps_parts[1], "2");
        let ps_caps: u16 = ps_parts[2].parse().unwrap();
        assert_eq!(
            ps_caps & (LI_CCAP_STEAM_ATTRIBUTES | LI_CCAP_STEAM_HAPTIC | LI_CCAP_STEAM_SETTINGS),
            0
        );
        assert_eq!(mgr.launch_playstation_mask(&ps), 1);

        mgr.reset();
        assert_eq!(mgr.forced_ctype(), CTYPE_UNKNOWN);
    }

    #[test]
    fn macos_ble_hid_enumeration_accepts_primary_usage_page_0x0001() {
        assert!(is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, 0x1303, 0x0001, -1, true));
        assert!(is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, 0x1303, 0x0001, 0, true));
        assert!(!is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, 0x1303, 0x0001, 1, true));
        assert!(!is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, 0x1303, 0x0001, -1, false));
        assert!(!is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, 0x1302, 0x0001, -1, true));
    }

    #[test]
    fn sc26_macos_hid_permission_error_detection() {
        assert!(is_macos_hid_permission_error(
            "IOHIDDeviceOpen failed: (0xE00002E2) not permitted"
        ));
        assert!(is_macos_hid_permission_error(
            "HID open failed: 0xe00002e2"
        ));
        assert!(is_macos_hid_permission_error(
            "Operation Not Permitted"
        ));
        assert!(!is_macos_hid_permission_error(
            "HID device disconnected (0xe00002c0)"
        ));
        assert!(!is_macos_hid_permission_error(""));
    }

    #[test]
    fn sc26_open_failure_notifies_once_and_rearms_only_on_a_granted_open() {
        use std::sync::atomic::AtomicUsize;

        struct PermissionBackendState {
            present: bool,
            fail_error: Option<String>,
            missing_access: bool,
            open_calls: usize,
        }

        struct PermissionBackend {
            state: Mutex<PermissionBackendState>,
            request_calls: AtomicUsize,
        }

        impl HidBackend for PermissionBackend {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                let st = self.state.lock().unwrap();
                if !st.present {
                    return Vec::new();
                }
                vec![HidDeviceInfo {
                    path: "/macos/ble/sc26".into(),
                    vid: VALVE_VENDOR_ID,
                    pid: 0x1303,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: -1,
                    busid: None,
                }]
            }

            fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
                let mut st = self.state.lock().unwrap();
                st.open_calls += 1;
                if let Some(err) = &st.fail_error {
                    return Err(err.clone());
                }
                Ok(Box::new(MockHidDevice {
                    state: Arc::new(Mutex::new(MockState::default())),
                }))
            }

            fn checks_input_monitoring(&self) -> bool {
                true
            }

            fn input_monitoring_missing(&self) -> bool {
                self.state.lock().unwrap().missing_access
            }

            fn input_monitoring_access_raw(&self) -> i32 {
                // Use the fake permission state even on a real Mac.
                i32::from(self.input_monitoring_missing())
            }

            fn request_input_monitoring(&self) {
                self.request_calls.fetch_add(1, Ordering::AcqRel);
            }
        }

        let backend = Arc::new(PermissionBackend {
            state: Mutex::new(PermissionBackendState {
                present: true,
                fail_error: Some("IOHIDDeviceOpen failed: (0xe00002e2)".into()),
                missing_access: true,
                open_calls: 0,
            }),
            request_calls: AtomicUsize::new(0),
        });

        // 1. Direct tracker check: the first failure explains (notice) without prompting;
        // the next failed attempt prompts once. Repeated same-error failures do neither again.
        let mut tracker = OpenFailureTracker::default();
        let first = tracker.note_failed(
            "/macos/ble/sc26",
            "IOHIDDeviceOpen failed: (0xe00002e2)",
            backend.as_ref(),
        );
        assert_eq!(
            first,
            OpenFailureOutcome {
                logged: true,
                emit_permission_notice: true,
            }
        );
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 0, "explained first, prompt deferred");

        let repeat = tracker.note_failed(
            "/macos/ble/sc26",
            "IOHIDDeviceOpen failed: (0xe00002e2)",
            backend.as_ref(),
        );
        assert_eq!(
            repeat,
            OpenFailureOutcome {
                logged: false,
                emit_permission_notice: false,
            }
        );
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 1, "prompted on the next attempt");

        // Device vanish re-arms only the log line: the permission notice and prompt are
        // process-sticky (the OS prompt never re-appears), so they must not repeat.
        tracker.retain_present(&[]);
        let after_vanish = tracker.note_failed(
            "/macos/ble/sc26",
            "IOHIDDeviceOpen failed: (0xe00002e2)",
            backend.as_ref(),
        );
        assert!(after_vanish.logged, "a reappearing device logs again");
        assert!(!after_vanish.emit_permission_notice, "but the notice does not repeat");
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

        // A successful open while permission is still missing does not re-arm either.
        tracker.note_opened("/macos/ble/sc26", backend.as_ref());
        let after_ungranted_open = tracker.note_failed(
            "/macos/ble/sc26",
            "IOHIDDeviceOpen failed: (0xe00002e2)",
            backend.as_ref(),
        );
        assert!(after_ungranted_open.logged);
        assert!(!after_ungranted_open.emit_permission_notice);
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

        // Once an open succeeds with permission granted, the flags re-arm.
        backend.state.lock().unwrap().missing_access = false;
        tracker.note_opened("/macos/ble/sc26", backend.as_ref());
        backend.state.lock().unwrap().missing_access = true;
        let after_granted_open = tracker.note_failed(
            "/macos/ble/sc26",
            "IOHIDDeviceOpen failed: (0xe00002e2)",
            backend.as_ref(),
        );
        assert!(after_granted_open.logged && after_granted_open.emit_permission_notice);
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 1, "re-armed sequence explains first again");
        let _ = tracker.note_failed("/macos/ble/sc26", "IOHIDDeviceOpen failed: (0xe00002e2)", backend.as_ref());
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 2, "and prompts on the next attempt");

        // 2. End-to-end sync Sc26Manager check.
        backend.request_calls.store(0, Ordering::Release);
        let reg = Registry::default();
        let mut mgr = Sc26Manager::with_backend(Arc::clone(&backend) as Arc<dyn HidBackend>);
        mgr.scan(&reg, &[], false, 4, true);
        let notice = mgr
            .take_permission_notice()
            .expect("first denied open emits permission notice");
        assert!(notice.contains("Input Monitoring"), "{notice}");
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 0, "notice first, prompt deferred");

        // Repeated forced rescans prompt once (on the second scan) and do not re-emit the notice.
        mgr.scan(&reg, &[], false, 4, true);
        mgr.scan(&reg, &[], false, 4, true);
        assert_eq!(mgr.take_permission_notice(), None);
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

        // Once open succeeds, controller links cleanly and no stale notice remains.
        {
            let mut st = backend.state.lock().unwrap();
            st.fail_error = None;
            st.missing_access = false;
        }
        mgr.scan(&reg, &[], false, 4, true);
        assert_eq!(mgr.count(), 1);
        assert_eq!(mgr.take_permission_notice(), None);

        // 3. End-to-end async worker Sc26Manager check.
        backend.request_calls.store(0, Ordering::Release);
        {
            let mut st = backend.state.lock().unwrap();
            st.present = true;
            st.fail_error = Some("IOHIDDeviceOpen failed: not permitted".into());
            st.missing_access = true;
            st.open_calls = 0;
        }
        let mut async_mgr = Sc26Manager::with_worker_backend_intervals(
            Arc::clone(&backend) as Arc<dyn HidBackend>,
            Duration::from_millis(10),
            Duration::from_secs(1),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut worker_notice = None;
        while Instant::now() < deadline {
            async_mgr.scan(&reg, &[], false, 4, false);
            if let Some(n) = async_mgr.take_permission_notice() {
                worker_notice = Some(n);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            worker_notice
                .as_deref()
                .is_some_and(|n| n.contains("Input Monitoring")),
            "worker must emit permission notice once: {worker_notice:?}"
        );
        // The second failure prompts. Wait for a further retry to finish,
        // even when a busy runner schedules the worker late.
        let deadline = Instant::now() + Duration::from_secs(2);
        while backend.state.lock().unwrap().open_calls < 4 {
            assert!(Instant::now() < deadline, "worker did not retry the denied open");
            std::thread::sleep(Duration::from_millis(5));
        }
        async_mgr.scan(&reg, &[], false, 4, true);
        assert_eq!(async_mgr.take_permission_notice(), None);
        assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

        // Allow open to succeed and verify the controller opens cleanly on the worker.
        {
            let mut st = backend.state.lock().unwrap();
            st.fail_error = None;
            st.missing_access = false;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && async_mgr.count() == 0 {
            async_mgr.scan(&reg, &[], false, 4, true);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(async_mgr.count(), 1);
        assert_eq!(async_mgr.take_permission_notice(), None);
        async_mgr.shutdown();
    }
}
