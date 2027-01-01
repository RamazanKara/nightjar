//! Steam Controller (2026) HID device/backend traits, interface filtering and deduplication,
//! and macOS Input Monitoring / Linux hidraw open-failure tracking.

use std::collections::HashMap;

use nightjar_policy::sc26_hid::{self, HID_VENDOR_USAGE_PAGE};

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
    is_sc26_hid_ids_for_os(
        vid,
        pid,
        usage_page,
        interface_number,
        cfg!(target_os = "macos"),
    )
}

pub(super) fn is_sc26_hid_ids_for_os(
    vid: u16,
    pid: u16,
    usage_page: u16,
    interface_number: i32,
    is_macos: bool,
) -> bool {
    if !sc26_hid::is_sc26(vid, pid) {
        return false;
    }
    // Proteus and Nereid have four controller interfaces. Reject the receiver's own
    // interface even when no controller interface or USB bus ID was found yet.
    if sc26_hid::is_sc26_puck(vid, pid)
        && interface_number >= 0
        && !(2..=5).contains(&interface_number)
    {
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
        if cfg!(target_os = "linux")
            && !is_macos
            && is_wired_single_interface(vid, pid, usage_page, interface_number)
        {
            return true;
        }
        return interface_number >= 2;
    }
    false
}

/// A controller on its cable (`28de:1302`) whose usage page could not be read, on interface 0 (or
/// -1 where the platform cannot tell). The cable-connected controller has one USB interface, with
/// its mouse, keyboard and controller collections all behind it, as in
/// `jlobue10/moonlight-qt` (`steamcontrollerlink.cpp`, GPL-3.0). A puck never matches: its
/// interfaces 0 and 1 are not controllers.
fn is_wired_single_interface(vid: u16, pid: u16, usage_page: u16, interface_number: i32) -> bool {
    usage_page == 0
        && interface_number <= 0
        && sc26_hid::is_sc26(vid, pid)
        && !sc26_hid::is_sc26_ble(vid, pid)
        && !sc26_hid::is_sc26_puck(vid, pid)
}

/// Returns whether an enumerated HID interface belongs to the SC26 vendor controller collection
/// (excluding the lizard mouse/keyboard boot collections on Windows, macOS, and Linux).
pub fn is_sc26_hid_interface(info: &HidDeviceInfo) -> bool {
    is_sc26_hid_ids(info.vid, info.pid, info.usage_page, info.interface_number)
}

/// Filters a raw enumerated HID node BEFORE reading OS path/USB-tree metadata so non-SC26 Valve
/// devices (Steam Deck, Valve Index, original Steam Controller) and SC26 lizard boot collections
/// never trigger `busid_of_path` (CfgMgr32 / `rusb` / sysfs) scans.
pub(super) fn collect_sc26_candidate(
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

/// The controller a wireless puck's interface belongs to: it has one interface for each controller
/// paired to it, at the numbers SDL's `SDL_hidapi_steam_triton.c` (zlib) lists.
fn puck_controller_interface(info: &HidDeviceInfo) -> Option<i32> {
    (sc26_hid::is_sc26_puck(info.vid, info.pid) && info.interface_number >= 0)
        .then_some(info.interface_number)
}

/// Filters enumerated HID entries to SC26 vendor interfaces and collapses duplicate interfaces
/// belonging to the same physical controller (e.g. Linux hidraw nodes lacking parsed usage pages or
/// listing multiple collections on the same hidraw path). A puck keeps one per controller.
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
                d.vid == info.vid
                    && d.pid == info.pid
                    && d.busid.as_deref() == Some(busid)
                    && match (
                        puck_controller_interface(d),
                        puck_controller_interface(&info),
                    ) {
                        (Some(existing), Some(new)) => existing == new,
                        _ => true,
                    }
            })
        {
            let existing_slot = puck_controller_interface(existing).is_some();
            let new_slot = puck_controller_interface(&info).is_some();
            let single = |d: &HidDeviceInfo| {
                is_wired_single_interface(d.vid, d.pid, d.usage_page, d.interface_number)
            };
            let prefer_new = if existing_slot != new_slot {
                new_slot
            } else if single(existing) != single(&info) {
                // Interface 0 without a usage page is the last choice: a node that was chosen
                // before it counted stays chosen.
                single(existing)
            } else {
                (info.usage_page == HID_VENDOR_USAGE_PAGE
                    && existing.usage_page != HID_VENDOR_USAGE_PAGE)
                    || (info.usage_page == existing.usage_page
                        && info.interface_number < existing.interface_number)
            };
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

/// Returns whether a Linux `/dev/hidraw*` open error string indicates missing udev or
/// `input`-group permissions (`EACCES` / `os error 13` or `EPERM` / `os error 1`).
pub(crate) fn is_linux_hidraw_permission_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("permission denied")
        || lower.contains("(os error 13)")
        || lower.contains("operation not permitted")
        || lower.contains("(os error 1)")
}

/// User-facing notice shown once on Linux when `/dev/hidraw*` cannot be opened due to permissions.
pub(super) fn linux_hidraw_permission_notice(path: &str) -> String {
    crate::strings::trf(
        "No permission to open {} for your Steam Controller. Install 70-nightjar-steam-controller.rules or add your user to the input group, then reconnect it.",
        &[&path],
    )
}

/// Abstract HID enumeration and open backend.
pub trait HidBackend: Send + Sync + 'static {
    fn enumerate_sc26(&self) -> Vec<HidDeviceInfo>;
    fn filter_host_controllers(&self, _local: bool) {}
    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String>;

    /// Whether this backend runs on a platform (macOS) where raw HID opens can fail due to
    /// missing Input Monitoring permission (`kIOReturnNotPermitted`).
    fn checks_input_monitoring(&self) -> bool {
        cfg!(target_os = "macos")
    }

    /// Whether this backend runs on a platform (Linux) where `/dev/hidraw*` opens can fail due
    /// to missing udev or `input`-group permissions (`EACCES` / `EPERM`).
    fn checks_hidraw_permission(&self) -> bool {
        cfg!(target_os = "linux")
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

    /// The worker can flag a request, but only the foreground launcher may prompt.
    fn request_input_monitoring(&self) {
        #[cfg(target_os = "macos")]
        super::input_monitoring::defer();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct OpenFailureOutcome {
    pub(super) logged: bool,
    pub(super) emit_permission_notice: bool,
    pub(super) emit_hidraw_permission_notice: bool,
}

#[derive(Default)]
pub(super) struct OpenFailureTracker {
    failed_paths: HashMap<String, String>,
    permission_requested: bool,
    permission_notified: bool,
    /// Last TCC state seen (0 granted, 1 denied, 2 unknown): a change back to Unknown
    /// (not-yet-asked, e.g. after a reset) re-arms the explain-then-request sequence.
    last_access_raw: Option<i32>,
}

impl OpenFailureTracker {
    pub(super) fn retain_present(&mut self, present_paths: &[&str]) {
        // Only the per-path failure record is forgotten (so a reappearing device logs
        // again). The permission flags stay sticky: the OS prompt is process-once, so
        // re-arming them on a transient empty enumeration would re-emit a notice that
        // has no prompt behind it, on every device flap.
        self.failed_paths
            .retain(|path, _| present_paths.contains(&path.as_str()));
    }

    pub(super) fn note_opened(&mut self, path: &str, backend: &dyn HidBackend) {
        self.failed_paths.remove(path);
        // Re-arm only once an open has actually succeeded with permission granted:
        // that is the one transition that proves the notice has been acted on.
        if self.failed_paths.is_empty() && !backend.input_monitoring_missing() {
            self.permission_requested = false;
            self.permission_notified = false;
        }
    }

    pub(super) fn note_failed(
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
        let mut emit_hidraw_permission_notice = false;
        if backend.checks_input_monitoring() {
            // Re-arm when the state falls back to Unknown (not asked / reset): the next
            // failure explains again and may prompt again instead of staying spent forever.
            let raw = backend.input_monitoring_access_raw();
            if raw == 2 && self.last_access_raw == Some(1) {
                self.permission_requested = false;
                self.permission_notified = false;
            }
            self.last_access_raw = Some(raw);
            if is_macos_hid_permission_error(error) || backend.input_monitoring_missing() {
                // Explain first. On a repeated failure, queue help for the launcher.
                if !self.permission_notified {
                    self.permission_notified = true;
                    emit_permission_notice = true;
                } else if !self.permission_requested {
                    self.permission_requested = true;
                    backend.request_input_monitoring();
                }
            }
        } else if backend.checks_hidraw_permission() && is_linux_hidraw_permission_error(error) {
            // Linux has no interactive OS prompt for /dev/hidraw*; explain once per denial episode.
            if !self.permission_notified {
                self.permission_notified = true;
                emit_hidraw_permission_notice = true;
            }
        }
        OpenFailureOutcome {
            logged,
            emit_permission_notice,
            emit_hidraw_permission_notice,
        }
    }

    pub(super) fn clear(&mut self) {
        // Permission flags deliberately survive: they are process-sticky (see
        // retain_present), and a manager restart must not re-emit the notice.
        self.failed_paths.clear();
    }
}
