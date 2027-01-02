//! Linux `/dev/hidraw*` access, `/sys/class/hidraw/*/device/uevent` fallback,
//! `/proc/bus/input/devices` matching, and exclusive device ownership for DualSense controllers
//! inside LG webOS app jails.
//!
//! Ported from Aurora TV (`dualsense_hid.c`, GuiDev1994/aurora-tv, GPL-3.0) and Punktfunk
//! `client-webos` (`src/platform/webos/hidraw.rs`, `src/platform/webos/dualsense.rs`,
//! Copyright (c) 2026 unom - Enrico Bühler, MIT OR Apache-2.0), changed by Rubylight, 2027-01-02:
//! uses hardcoded Linux hidraw ioctls without kernel headers, falls back to sysfs `uevent`
//! (`HID_UNIQ`) and strict single-pad Bluetooth matching on pre-5.6 webOS kernels lacking
//! `HIDIOCGRAWUNIQ`, requires Sony DualSense VID/PID, refuses uncertain multi-pad matches,
//! enforces process-wide exclusive claims so one OS device never belongs to two pads, and exposes
//! a pure trait for fake-hidraw unit tests.

use std::collections::HashSet;
use std::ffi::CString;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use nightjar_desktop_config::dualsense_reports::{
    SONY_VENDOR_ID, format_mac_colon, is_dualsense_pid, normalize_serial,
};

/// Linux `BUS_USB`.
pub const BUS_USB: u32 = 0x03;
/// Linux `BUS_BLUETOOTH`.
pub const BUS_BLUETOOTH: u32 = 0x05;

const MAX_HIDRAW_NODES: usize = 16;

const fn ior(magic: u8, nr: u8, size: usize) -> libc::c_ulong {
    ((2u32 << 30) | (((size as u32) & 0x3FFF) << 16) | ((magic as u32) << 8) | (nr as u32))
        as libc::c_ulong
}

const HIDIOCGRAWINFO: libc::c_ulong = ior(b'H', 0x03, std::mem::size_of::<HidrawDevInfo>());
const HIDIOCGRAWPHYS_128: libc::c_ulong = ior(b'H', 0x05, 128);
const HIDIOCGRAWUNIQ_128: libc::c_ulong = ior(b'H', 0x08, 128);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct HidrawDevInfo {
    bustype: u32,
    vendor: i16,
    product: i16,
}

/// Bus transport of a discovered DualSense controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BusKind {
    Usb,
    Bluetooth,
}

/// Metadata probed from a candidate `/dev/hidrawN` node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidrawNodeInfo {
    pub path: String,
    pub bus: BusKind,
    pub vendor: u16,
    pub product: u16,
    pub uniq: Option<String>,
    pub usb_path: Option<String>,
}

/// Result of matching a specific SDL DualSense controller to its OS transport identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredPad {
    pub bus: BusKind,
    pub vendor: u16,
    pub product: u16,
    pub hidraw_path: Option<String>,
    pub bt_address: Option<String>,
    pub usb_path: Option<String>,
}

/// Compact diagnostic counters collected during one live discovery pass (no MACs or serials).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiscoverDiag {
    pub hidraw_seen: u32,
    pub hidraw_dualsense: u32,
    pub open_eacces: u32,
    pub open_other_err: u32,
    pub last_open_errno: i32,
    pub claimed_skipped: u32,
    pub proc_readable: bool,
    pub proc_ds: u32,
    pub has_sdl_path: bool,
    pub has_sdl_serial: bool,
    pub known_dualsense_pads: u32,
    pub claim_conflict: bool,
}

/// Exclusive ownership table preventing two pads from ever claiming the same `/dev/hidrawN`,
/// Bluetooth address, or USB ALSA card at the same time.
#[derive(Default)]
pub struct DeviceRegistry {
    hidraw_paths: HashSet<String>,
    bt_addresses: HashSet<String>,
    alsa_cards: HashSet<u32>,
}

impl DeviceRegistry {
    pub fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }

    pub fn global() -> &'static Arc<Mutex<Self>> {
        static REGISTRY: OnceLock<Arc<Mutex<DeviceRegistry>>> = OnceLock::new();
        REGISTRY.get_or_init(Self::new)
    }

    /// Snapshot of currently claimed `/dev/hidraw*` paths so live discovery avoids re-opening an
    /// already-owned descriptor.
    pub fn claimed_hidraw_paths(reg: &Arc<Mutex<Self>>) -> HashSet<String> {
        reg.lock()
            .unwrap_or_else(|p| p.into_inner())
            .hidraw_paths
            .clone()
    }

    /// Atomically claims `hidraw_path` and/or `bt_address` if neither is already held by another
    /// live controller. Returns `None` on conflict or if both are `None`.
    pub fn try_claim_pad(
        reg: &Arc<Mutex<Self>>,
        hidraw_path: Option<&str>,
        bt_address: Option<&str>,
    ) -> Option<DeviceClaim> {
        let norm_bt = bt_address.map(normalize_serial).filter(|s| !s.is_empty());
        if hidraw_path.is_none() && norm_bt.is_none() {
            return None;
        }
        let mut guard = reg.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(path) = hidraw_path
            && guard.hidraw_paths.contains(path)
        {
            return None;
        }
        if let Some(ref bt) = norm_bt
            && guard.bt_addresses.contains(bt)
        {
            return None;
        }
        let owned_hidraw = hidraw_path.map(|p| {
            let s = p.to_owned();
            guard.hidraw_paths.insert(s.clone());
            s
        });
        let owned_bt = norm_bt.inspect(|bt| {
            guard.bt_addresses.insert(bt.clone());
        });
        Some(DeviceClaim {
            registry: Arc::clone(reg),
            hidraw_path: owned_hidraw,
            bt_address: owned_bt,
            alsa_card: None,
        })
    }
}

/// RAII ownership guard for one controller's claimed OS devices; releases all claims on drop.
pub struct DeviceClaim {
    registry: Arc<Mutex<DeviceRegistry>>,
    hidraw_path: Option<String>,
    bt_address: Option<String>,
    alsa_card: Option<u32>,
}

impl DeviceClaim {
    /// Atomically claims USB ALSA `card` for this pad; returns `false` if another pad holds it.
    pub fn try_claim_alsa_card(&mut self, card: u32) -> bool {
        let mut guard = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.alsa_cards.insert(card) {
            return false;
        }
        self.alsa_card = Some(card);
        true
    }
}

impl Drop for DeviceClaim {
    fn drop(&mut self) {
        let mut guard = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(ref path) = self.hidraw_path {
            guard.hidraw_paths.remove(path);
        }
        if let Some(ref bt) = self.bt_address {
            guard.bt_addresses.remove(bt);
        }
        if let Some(card) = self.alsa_card {
            guard.alsa_cards.remove(&card);
        }
    }
}

/// Non-blocking hidraw write result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidWriteOutcome {
    Written,
    Busy,
    Error(i32),
}

/// Abstract writable HID transport so DualSense workers can be tested against a fake hidraw.
pub trait HidWrite: Send {
    fn write_report(&mut self, report: &[u8], wait_ms: i32) -> HidWriteOutcome;
    fn path(&self) -> &str;
}

enum OpenError {
    Errno(i32),
    NotDualSense,
}

/// An open read-write `/dev/hidrawN` descriptor (`O_RDWR | O_NONBLOCK | O_CLOEXEC`).
pub struct RealHidraw {
    fd: libc::c_int,
    path: String,
}

impl RealHidraw {
    /// Opens `path` read-write and verifies via `HIDIOCGRAWINFO` that it is a Sony DualSense /
    /// DualSense Edge on USB or Bluetooth.
    fn open_dualsense(path: &str) -> Result<(Self, HidrawNodeInfo), OpenError> {
        let c_path = CString::new(path).map_err(|_| OpenError::Errno(libc::EINVAL))?;
        // SAFETY: `c_path` is a valid NUL-terminated path.
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(OpenError::Errno(last_errno()));
        }
        let handle = Self {
            fd,
            path: path.to_owned(),
        };
        let info = handle.probe_info().ok_or(OpenError::NotDualSense)?;
        Ok((handle, info))
    }

    fn probe_info(&self) -> Option<HidrawNodeInfo> {
        let mut raw = HidrawDevInfo::default();
        // SAFETY: `raw` matches `struct hidraw_devinfo` (8 bytes).
        if unsafe { libc::ioctl(self.fd, HIDIOCGRAWINFO, &raw mut raw) } < 0 {
            return None;
        }
        let vendor = raw.vendor as u16;
        let product = raw.product as u16;
        if vendor != SONY_VENDOR_ID || !is_dualsense_pid(product) {
            return None;
        }
        let bus = match raw.bustype {
            BUS_USB => BusKind::Usb,
            BUS_BLUETOOTH => BusKind::Bluetooth,
            _ => return None,
        };
        // On Linux < 5.6 (webOS 4/5/6), `HIDIOCGRAWUNIQ` does not exist; fall back to
        // `/sys/class/hidraw/<node>/device/uevent` (`HID_UNIQ=...`), which exists on older kernels.
        let uevent = read_sysfs_hidraw_uevent(&self.path);
        let uniq = self
            .read_string_ioctl(HIDIOCGRAWUNIQ_128)
            .or_else(|| uevent.as_deref().and_then(parse_hid_uevent_uniq));
        let usb_path = (bus == BusKind::Usb)
            .then(|| {
                self.read_string_ioctl(HIDIOCGRAWPHYS_128)
                    .or_else(|| uevent.as_deref().and_then(parse_hid_uevent_phys))
            })
            .flatten()
            .and_then(|phys| parse_usb_path(&phys));
        Some(HidrawNodeInfo {
            path: self.path.clone(),
            bus,
            vendor,
            product,
            uniq,
            usb_path,
        })
    }

    fn read_string_ioctl(&self, req: libc::c_ulong) -> Option<String> {
        let mut buf = [0u8; 128];
        // SAFETY: `buf` is 128 bytes, matching `HIDIOCGRAW*_128`.
        let rc = unsafe { libc::ioctl(self.fd, req, buf.as_mut_ptr()) };
        if rc <= 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let s = std::str::from_utf8(&buf[..end]).ok()?.trim();
        (!s.is_empty()).then(|| s.to_owned())
    }
}

impl HidWrite for RealHidraw {
    fn write_report(&mut self, report: &[u8], wait_ms: i32) -> HidWriteOutcome {
        // SAFETY: `self.fd` is open until `Drop`; `report` is a valid byte slice.
        let n = unsafe { libc::write(self.fd, report.as_ptr().cast(), report.len()) };
        if n == report.len() as isize {
            return HidWriteOutcome::Written;
        }
        if n >= 0 {
            return HidWriteOutcome::Error(libc::EIO);
        }
        let err = last_errno();
        if err == libc::EINTR {
            return HidWriteOutcome::Busy;
        }
        if err != libc::EAGAIN {
            return HidWriteOutcome::Error(err);
        }
        if wait_ms <= 0 {
            return HidWriteOutcome::Busy;
        }
        let mut pfd = libc::pollfd {
            fd: self.fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: `pfd` points to a single valid `pollfd`.
        let prc = unsafe { libc::poll(&raw mut pfd, 1, wait_ms) };
        if prc == 0 {
            // Preserve the original `EAGAIN` condition as `Busy` instead of reading stale errno.
            return HidWriteOutcome::Busy;
        }
        if prc < 0 {
            let perr = last_errno();
            return if perr == libc::EINTR {
                HidWriteOutcome::Busy
            } else {
                HidWriteOutcome::Error(perr)
            };
        }
        // SAFETY: retrying write on open `self.fd`.
        let n2 = unsafe { libc::write(self.fd, report.as_ptr().cast(), report.len()) };
        if n2 == report.len() as isize {
            HidWriteOutcome::Written
        } else if n2 >= 0 {
            HidWriteOutcome::Error(libc::EIO)
        } else {
            let err2 = last_errno();
            if err2 == libc::EAGAIN || err2 == libc::EINTR {
                HidWriteOutcome::Busy
            } else {
                HidWriteOutcome::Error(err2)
            }
        }
    }

    fn path(&self) -> &str {
        &self.path
    }
}

impl Drop for RealHidraw {
    fn drop(&mut self) {
        // SAFETY: `self.fd` came from `libc::open` and is closed once.
        unsafe { libc::close(self.fd) };
    }
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

fn read_sysfs_hidraw_uevent(hidraw_path: &str) -> Option<String> {
    let node = Path::new(hidraw_path).file_name()?.to_str()?;
    std::fs::read_to_string(format!("/sys/class/hidraw/{node}/device/uevent")).ok()
}

/// Parses `HID_UNIQ=...` from `/sys/class/hidraw/<node>/device/uevent` (works on Linux < 5.6
/// where `HIDIOCGRAWUNIQ` does not exist).
pub fn parse_hid_uevent_uniq(uevent: &str) -> Option<String> {
    for line in uevent.lines() {
        if let Some(val) = line.strip_prefix("HID_UNIQ=") {
            let s = val.trim();
            if !s.is_empty() {
                return Some(s.to_owned());
            }
        }
    }
    None
}

/// Parses `HID_PHYS=...` from `/sys/class/hidraw/<node>/device/uevent`.
pub fn parse_hid_uevent_phys(uevent: &str) -> Option<String> {
    for line in uevent.lines() {
        if let Some(val) = line.strip_prefix("HID_PHYS=") {
            let s = val.trim();
            if !s.is_empty() {
                return Some(s.to_owned());
            }
        }
    }
    None
}

/// Extracts the USB bus path (`usb-<host>-<port>`) from a hidraw `phys` string.
pub fn parse_usb_path(phys: &str) -> Option<String> {
    let prefix = phys.split("/input").next()?.trim();
    (!prefix.is_empty()).then(|| prefix.to_owned())
}

/// One DualSense record parsed from `/proc/bus/input/devices`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcInputRecord {
    pub bus: BusKind,
    pub vendor: u16,
    pub product: u16,
    pub uniq: Option<String>,
    pub handlers: Vec<String>,
    pub sysfs: Option<String>,
}

/// Parses DualSense / DualSense Edge records from `/proc/bus/input/devices`.
pub fn parse_proc_input_dualsense(contents: &str) -> Vec<ProcInputRecord> {
    let mut records = Vec::new();
    for block in contents.split("\n\n") {
        let mut bus = None;
        let mut vendor = 0u16;
        let mut product = 0u16;
        let mut uniq = None;
        let mut handlers = Vec::new();
        let mut sysfs = None;
        for line in block.lines() {
            let Some((tag, rest)) = line.split_once(": ") else {
                continue;
            };
            match tag {
                "I" => {
                    for field in rest.split_whitespace() {
                        if let Some(v) = field.strip_prefix("Bus=") {
                            bus = match u32::from_str_radix(v, 16).ok() {
                                Some(BUS_USB) => Some(BusKind::Usb),
                                Some(BUS_BLUETOOTH) => Some(BusKind::Bluetooth),
                                _ => None,
                            };
                        } else if let Some(v) = field.strip_prefix("Vendor=") {
                            vendor = u16::from_str_radix(v, 16).unwrap_or(0);
                        } else if let Some(v) = field.strip_prefix("Product=") {
                            product = u16::from_str_radix(v, 16).unwrap_or(0);
                        }
                    }
                }
                "U" => {
                    if let Some(val) = rest.strip_prefix("Uniq=") {
                        let s = val.trim();
                        if !s.is_empty() {
                            uniq = Some(s.to_owned());
                        }
                    }
                }
                "H" => {
                    if let Some(val) = rest.strip_prefix("Handlers=") {
                        handlers.extend(val.split_whitespace().map(str::to_owned));
                    }
                }
                "S" => {
                    if let Some(val) = rest.strip_prefix("Sysfs=") {
                        let s = val.trim();
                        if !s.is_empty() {
                            sysfs = Some(s.to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(bus) = bus
            && vendor == SONY_VENDOR_ID
            && is_dualsense_pid(product)
        {
            records.push(ProcInputRecord {
                bus,
                vendor,
                product,
                uniq,
                handlers,
                sysfs,
            });
        }
    }
    records
}

/// Counts distinct physical DualSense controllers in `/proc/bus/input/devices` (collapsing the
/// gamepad, motion-sensor, and touchpad sub-devices that `hid-playstation` registers per pad).
pub fn distinct_proc_dualsense_count(
    proc_records: &[ProcInputRecord],
    bus_filter: Option<BusKind>,
) -> usize {
    let mut keys: HashSet<(BusKind, u8, String)> = HashSet::new();
    for (idx, rec) in proc_records.iter().enumerate() {
        if bus_filter.is_some_and(|want| rec.bus != want) {
            continue;
        }
        if let Some(uniq) = rec
            .uniq
            .as_deref()
            .map(normalize_serial)
            .filter(|s| !s.is_empty())
        {
            keys.insert((rec.bus, 0, uniq));
        } else if let Some(sysfs) = rec.sysfs.as_deref() {
            let parent = sysfs.split("/input/").next().unwrap_or(sysfs).to_owned();
            keys.insert((rec.bus, 1, parent));
        } else {
            keys.insert((rec.bus, 2, idx.to_string()));
        }
    }
    keys.len()
}

fn node_uniq_is_empty(node: &HidrawNodeInfo) -> bool {
    node.uniq
        .as_deref()
        .map(normalize_serial)
        .is_none_or(|u| u.is_empty())
}

/// On old Linux kernels (< 5.6, webOS 4/5/6) where both `HIDIOCGRAWUNIQ` and sysfs `uevent` lack
/// `HID_UNIQ`, matches the lone Bluetooth DualSense hidraw node when exactly one Bluetooth
/// DualSense is connected and exactly one DualSense controller is known to the app.
fn lone_unidentified_bt_node<'a>(
    nodes: &[&'a HidrawNodeInfo],
    proc_records: &[ProcInputRecord],
    known_dualsense_pads: usize,
) -> Option<&'a HidrawNodeInfo> {
    if known_dualsense_pads > 1 {
        return None;
    }
    if distinct_proc_dualsense_count(proc_records, Some(BusKind::Bluetooth)) > 1 {
        return None;
    }
    let bt_nodes: Vec<&HidrawNodeInfo> = nodes
        .iter()
        .copied()
        .filter(|n| n.bus == BusKind::Bluetooth)
        .collect();
    if bt_nodes.len() == 1 && node_uniq_is_empty(bt_nodes[0]) {
        Some(bt_nodes[0])
    } else {
        None
    }
}

/// Pure matcher that selects the right DualSense transport and hidraw node for one SDL controller
/// given probed `/dev/hidraw*` nodes, `/proc/bus/input/devices` records, and how many Sony
/// DualSense controllers are currently known to the app (`known_dualsense_pads`).
///
/// Only Sony DualSense / DualSense Edge VID/PIDs (`0x054C` + `0x0CE6`/`0x0DF2`) are accepted;
/// returns `None` whenever routing is uncertain so no wrong controller ever receives reports.
pub fn match_dualsense(
    sdl_path: Option<&str>,
    sdl_serial: Option<&str>,
    sdl_vendor: u16,
    sdl_product: u16,
    known_dualsense_pads: usize,
    nodes: &[HidrawNodeInfo],
    proc_records: &[ProcInputRecord],
) -> Option<DiscoveredPad> {
    // Only Sony DualSense / DualSense Edge hardware ever receives DualSense HID/Luna reports.
    if sdl_vendor != SONY_VENDOR_ID || !is_dualsense_pid(sdl_product) {
        return None;
    }
    let sony_nodes: Vec<&HidrawNodeInfo> = nodes
        .iter()
        .filter(|n| n.vendor == SONY_VENDOR_ID && is_dualsense_pid(n.product))
        .collect();
    let wanted_serial = sdl_serial.map(normalize_serial).filter(|s| !s.is_empty());

    // 1. Direct `/dev/hidrawN` path from SDL_GameControllerPath.
    if let Some(path) = sdl_path.filter(|p| p.starts_with("/dev/hidraw"))
        && let Some(node) = sony_nodes.iter().find(|n| n.path == path)
    {
        return Some(discovered_from_node(node, sdl_serial));
    }

    // 2. Evdev `/dev/input/eventN` path matched against `/proc/bus/input/devices`.
    let proc_match = sdl_path
        .and_then(|p| p.rsplit('/').next())
        .filter(|name| name.starts_with("event"))
        .and_then(|event| {
            proc_records
                .iter()
                .find(|r| r.handlers.iter().any(|h| h == event))
        });

    let effective_serial = wanted_serial.clone().or_else(|| {
        proc_match
            .and_then(|r| r.uniq.as_deref())
            .map(normalize_serial)
            .filter(|s| !s.is_empty())
    });

    // Determine bus preference from `/proc/bus/input/devices` when matched by handler or serial.
    let proc_for_serial = proc_match.or_else(|| {
        effective_serial.as_deref().and_then(|wanted| {
            proc_records.iter().find(|r| {
                r.uniq
                    .as_deref()
                    .map(normalize_serial)
                    .is_some_and(|u| u == wanted)
            })
        })
    });

    // 3. Match a hidraw node by normalized serial/MAC (preferring matching bus when known).
    if let Some(wanted) = effective_serial.as_deref() {
        let serial_nodes: Vec<&HidrawNodeInfo> = sony_nodes
            .iter()
            .copied()
            .filter(|n| {
                n.uniq
                    .as_deref()
                    .map(normalize_serial)
                    .is_some_and(|u| u == wanted)
            })
            .collect();
        if let Some(rec) = proc_for_serial {
            if let Some(exact_bus) = serial_nodes.iter().find(|n| n.bus == rec.bus) {
                return Some(discovered_from_node(exact_bus, sdl_serial));
            }
            if rec.bus == BusKind::Bluetooth {
                let bt_address = rec
                    .uniq
                    .as_deref()
                    .and_then(format_mac_colon)
                    .or_else(|| sdl_serial.and_then(format_mac_colon));
                // On pre-5.6 kernels lacking `HIDIOCGRAWUNIQ` (and without readable sysfs uevent),
                // use the lone Bluetooth hidraw node when only one BT DualSense exists — never
                // claiming a USB hidraw node.
                if let Some(bt_node) =
                    lone_unidentified_bt_node(&sony_nodes, proc_records, known_dualsense_pads)
                {
                    return Some(DiscoveredPad {
                        bus: BusKind::Bluetooth,
                        vendor: bt_node.vendor,
                        product: bt_node.product,
                        hidraw_path: Some(bt_node.path.clone()),
                        bt_address,
                        usb_path: None,
                    });
                }
                return bt_address.map(|addr| DiscoveredPad {
                    bus: BusKind::Bluetooth,
                    vendor: rec.vendor,
                    product: rec.product,
                    hidraw_path: None,
                    bt_address: Some(addr),
                    usb_path: None,
                });
            }
        }
        if serial_nodes.len() == 1 {
            return Some(discovered_from_node(serial_nodes[0], sdl_serial));
        }
    }

    // 4. Proc record exists for Bluetooth without a serial-matched hidraw node.
    if let Some(rec) = proc_for_serial
        && rec.bus == BusKind::Bluetooth
    {
        let bt_address = rec
            .uniq
            .as_deref()
            .and_then(format_mac_colon)
            .or_else(|| sdl_serial.and_then(format_mac_colon));
        if let Some(bt_node) =
            lone_unidentified_bt_node(&sony_nodes, proc_records, known_dualsense_pads)
        {
            return Some(DiscoveredPad {
                bus: BusKind::Bluetooth,
                vendor: bt_node.vendor,
                product: bt_node.product,
                hidraw_path: Some(bt_node.path.clone()),
                bt_address,
                usb_path: None,
            });
        }
        return bt_address.map(|addr| DiscoveredPad {
            bus: BusKind::Bluetooth,
            vendor: rec.vendor,
            product: rec.product,
            hidraw_path: None,
            bt_address: Some(addr),
            usb_path: None,
        });
    }

    // 5. Unambiguous single-pad fallbacks (never guessing between two DualSense controllers).
    if let Some(rec) = proc_for_serial
        && distinct_proc_dualsense_count(proc_records, Some(rec.bus)) <= 1
    {
        let same_bus: Vec<&HidrawNodeInfo> = sony_nodes
            .iter()
            .copied()
            .filter(|n| n.bus == rec.bus)
            .collect();
        if same_bus.len() == 1 && node_uniq_is_empty(same_bus[0]) {
            return Some(discovered_from_node(same_bus[0], sdl_serial));
        }
    }

    if effective_serial.is_none()
        && proc_match.is_none()
        && known_dualsense_pads <= 1
        && distinct_proc_dualsense_count(proc_records, None) <= 1
    {
        if sony_nodes.len() == 1 {
            return Some(discovered_from_node(sony_nodes[0], sdl_serial));
        }
        // Single Bluetooth DualSense in `/proc/bus/input/devices` with no hidraw nodes at all.
        let mut bt_macs: Vec<(u16, u16, String)> = proc_records
            .iter()
            .filter(|r| r.bus == BusKind::Bluetooth)
            .filter_map(|r| Some((r.vendor, r.product, format_mac_colon(r.uniq.as_deref()?)?)))
            .collect();
        bt_macs.sort_unstable();
        bt_macs.dedup();
        if bt_macs.len() == 1 && sony_nodes.is_empty() {
            let (vendor, product, addr) = bt_macs.swap_remove(0);
            return Some(DiscoveredPad {
                bus: BusKind::Bluetooth,
                vendor,
                product,
                hidraw_path: None,
                bt_address: Some(addr),
                usb_path: None,
            });
        }
    }

    // 6. Last resort: SDL gave a MAC serial on a verified Sony DualSense Bluetooth pad whose
    // hidraw is hidden in the jail and `/proc/bus/input/devices` was unreadable.
    if sony_nodes.is_empty()
        && proc_records.is_empty()
        && let Some(addr) = sdl_serial.and_then(format_mac_colon)
    {
        return Some(DiscoveredPad {
            bus: BusKind::Bluetooth,
            vendor: sdl_vendor,
            product: sdl_product,
            hidraw_path: None,
            bt_address: Some(addr),
            usb_path: None,
        });
    }

    None
}

fn discovered_from_node(node: &HidrawNodeInfo, sdl_serial: Option<&str>) -> DiscoveredPad {
    let bt_address = (node.bus == BusKind::Bluetooth)
        .then(|| {
            node.uniq
                .as_deref()
                .and_then(format_mac_colon)
                .or_else(|| sdl_serial.and_then(format_mac_colon))
        })
        .flatten();
    DiscoveredPad {
        bus: node.bus,
        vendor: node.vendor,
        product: node.product,
        hidraw_path: Some(node.path.clone()),
        bt_address,
        usb_path: node.usb_path.clone(),
    }
}

/// Scans `/dev/hidraw0..15` and `/proc/bus/input/devices` on the live system, matches one Sony
/// DualSense controller, and atomically claims its OS device(s) in [`DeviceRegistry::global`].
pub fn discover_live(
    sdl_path: Option<&str>,
    sdl_serial: Option<&str>,
    sdl_vendor: u16,
    sdl_product: u16,
    known_dualsense_pads: usize,
) -> Result<(DiscoveredPad, Option<RealHidraw>, DeviceClaim, DiscoverDiag), DiscoverDiag> {
    let mut diag = DiscoverDiag {
        has_sdl_path: sdl_path.is_some(),
        has_sdl_serial: sdl_serial.is_some_and(|s| !s.is_empty()),
        known_dualsense_pads: known_dualsense_pads as u32,
        ..DiscoverDiag::default()
    };
    if sdl_vendor != SONY_VENDOR_ID || !is_dualsense_pid(sdl_product) {
        return Err(diag);
    }

    let registry = DeviceRegistry::global();
    let claimed_paths = DeviceRegistry::claimed_hidraw_paths(registry);

    // Try SDL's exact hidraw path first if present and unclaimed.
    if let Some(path) = sdl_path.filter(|p| p.starts_with("/dev/hidraw")) {
        if claimed_paths.contains(path) {
            diag.claimed_skipped += 1;
            diag.claim_conflict = true;
            return Err(diag);
        }
        diag.hidraw_seen += 1;
        match RealHidraw::open_dualsense(path) {
            Ok((handle, info)) => {
                diag.hidraw_dualsense += 1;
                let discovered = discovered_from_node(&info, sdl_serial);
                let Some(claim) = DeviceRegistry::try_claim_pad(
                    registry,
                    discovered.hidraw_path.as_deref(),
                    discovered.bt_address.as_deref(),
                ) else {
                    diag.claim_conflict = true;
                    return Err(diag);
                };
                return Ok((discovered, Some(handle), claim, diag));
            }
            Err(OpenError::Errno(e)) => {
                if e == libc::EACCES || e == libc::EPERM {
                    diag.open_eacces += 1;
                } else {
                    diag.open_other_err += 1;
                }
                diag.last_open_errno = e;
            }
            Err(OpenError::NotDualSense) => {}
        }
    }

    let mut opened = Vec::new();
    let mut infos = Vec::new();
    for i in 0..MAX_HIDRAW_NODES {
        let candidate = format!("/dev/hidraw{i}");
        if !Path::new(&candidate).exists() {
            continue;
        }
        diag.hidraw_seen += 1;
        if claimed_paths.contains(&candidate) {
            diag.claimed_skipped += 1;
            continue;
        }
        match RealHidraw::open_dualsense(&candidate) {
            Ok((handle, info)) => {
                diag.hidraw_dualsense += 1;
                infos.push(info);
                opened.push(handle);
            }
            Err(OpenError::Errno(e)) => {
                if e == libc::EACCES || e == libc::EPERM {
                    diag.open_eacces += 1;
                } else {
                    diag.open_other_err += 1;
                }
                diag.last_open_errno = e;
            }
            Err(OpenError::NotDualSense) => {}
        }
    }

    let proc_records = match std::fs::read_to_string("/proc/bus/input/devices") {
        Ok(text) => {
            diag.proc_readable = true;
            let parsed = parse_proc_input_dualsense(&text);
            diag.proc_ds = distinct_proc_dualsense_count(&parsed, None) as u32;
            parsed
        }
        Err(_) => Vec::new(),
    };

    let Some(discovered) = match_dualsense(
        sdl_path,
        sdl_serial,
        sdl_vendor,
        sdl_product,
        known_dualsense_pads,
        &infos,
        &proc_records,
    ) else {
        return Err(diag);
    };

    let Some(claim) = DeviceRegistry::try_claim_pad(
        registry,
        discovered.hidraw_path.as_deref(),
        discovered.bt_address.as_deref(),
    ) else {
        diag.claim_conflict = true;
        return Err(diag);
    };

    let handle = discovered
        .hidraw_path
        .as_deref()
        .and_then(|path| opened.into_iter().find(|h| h.path == path));
    Ok((discovered, handle, claim, diag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_config::dualsense_reports::{
        DUALSENSE_EDGE_PRODUCT_ID, DUALSENSE_PRODUCT_ID,
    };

    const PROC_SAMPLE: &str = "\
I: Bus=0005 Vendor=054c Product=0ce6 Version=8100
N: Name=\"Wireless Controller\"
P: Phys=a0:b1:c2:d3:e4:f5
S: Sysfs=/devices/virtual/misc/uhid/0005:054C:0CE6.0001/input/input5
U: Uniq=11:22:33:44:55:66
H: Handlers=event5 js0

I: Bus=0003 Vendor=054c Product=0df2 Version=8111
N: Name=\"DualSense Edge Wireless Controller\"
P: Phys=usb-xhci-hcd.1.auto-1/input3
S: Sysfs=/devices/platform/xhci/usb1/1-1/input/input8
U: Uniq=aa:bb:cc:dd:ee:ff
H: Handlers=event8 js1

I: Bus=0003 Vendor=045e Product=0b12 Version=050f
N: Name=\"Xbox Series X Controller\"
U: Uniq=99:88:77:66:55:44
H: Handlers=event9 js2
";

    const PROC_ONE_BT: &str = "\
I: Bus=0005 Vendor=054c Product=0ce6 Version=8100
N: Name=\"DualSense Wireless Controller\"
S: Sysfs=/devices/virtual/misc/uhid/0005:054C:0CE6.0001/input/input5
U: Uniq=11:22:33:44:55:66
H: Handlers=event5 js0

I: Bus=0005 Vendor=054c Product=0ce6 Version=8100
N: Name=\"DualSense Wireless Controller Motion Sensors\"
S: Sysfs=/devices/virtual/misc/uhid/0005:054C:0CE6.0001/input/input6
U: Uniq=11:22:33:44:55:66
H: Handlers=event6

I: Bus=0005 Vendor=054c Product=0ce6 Version=8100
N: Name=\"DualSense Wireless Controller Touchpad\"
S: Sysfs=/devices/virtual/misc/uhid/0005:054C:0CE6.0001/input/input7
U: Uniq=11:22:33:44:55:66
H: Handlers=event7
";

    #[test]
    fn proc_input_parser_keeps_only_dualsense_and_distinguishes_usb_from_bt() {
        let records = parse_proc_input_dualsense(PROC_SAMPLE);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].bus, BusKind::Bluetooth);
        assert_eq!(records[0].product, DUALSENSE_PRODUCT_ID);
        assert_eq!(records[0].uniq.as_deref(), Some("11:22:33:44:55:66"));
        assert_eq!(records[1].bus, BusKind::Usb);
        assert_eq!(records[1].product, DUALSENSE_EDGE_PRODUCT_ID);
        assert_eq!(records[1].uniq.as_deref(), Some("aa:bb:cc:dd:ee:ff"));

        // `hid-playstation` emits 3 input entries per physical pad; distinct count must be 1.
        let one_bt = parse_proc_input_dualsense(PROC_ONE_BT);
        assert_eq!(one_bt.len(), 3);
        assert_eq!(distinct_proc_dualsense_count(&one_bt, None), 1);
    }

    #[test]
    fn uevent_parser_extracts_hid_uniq_and_phys_on_old_kernels() {
        const UEVENT: &str = "\
DRIVER=playstation
HID_ID=0005:0000054C:00000CE6
HID_NAME=DualSense Wireless Controller
HID_PHYS=a0:b1:c2:d3:e4:f5
HID_UNIQ=11:22:33:44:55:66
MODALIAS=hid:b0005g0001v0000054Cp00000CE6
";
        assert_eq!(
            parse_hid_uevent_uniq(UEVENT).as_deref(),
            Some("11:22:33:44:55:66")
        );
        assert_eq!(
            parse_hid_uevent_phys(UEVENT).as_deref(),
            Some("a0:b1:c2:d3:e4:f5")
        );
        assert_eq!(parse_hid_uevent_uniq("HID_UNIQ=\n"), None);
    }

    #[test]
    fn old_kernel_without_hidiocgrawuniq_matches_lone_bt_hidraw_only_when_single_pad() {
        let old_kernel_bt_node = vec![HidrawNodeInfo {
            path: "/dev/hidraw0".into(),
            bus: BusKind::Bluetooth,
            vendor: SONY_VENDOR_ID,
            product: DUALSENSE_PRODUCT_ID,
            uniq: None, // Linux < 5.6: HIDIOCGRAWUNIQ absent and sysfs unreadable
            usb_path: None,
        }];
        let one_bt_proc = parse_proc_input_dualsense(PROC_ONE_BT);

        // Exactly 1 BT DualSense + 1 known DualSense: matches both BT hidraw and MAC!
        let found = match_dualsense(
            Some("/dev/input/event5"),
            Some("11:22:33:44:55:66"),
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            1,
            &old_kernel_bt_node,
            &one_bt_proc,
        )
        .expect("lone BT pad on old kernel must match BT hidraw");
        assert_eq!(found.bus, BusKind::Bluetooth);
        assert_eq!(found.hidraw_path.as_deref(), Some("/dev/hidraw0"));
        assert_eq!(found.bt_address.as_deref(), Some("11:22:33:44:55:66"));

        // With 2 DualSense pads known to the app, do NOT guess the unidentified BT hidraw node.
        let two_pads = match_dualsense(
            Some("/dev/input/event5"),
            Some("11:22:33:44:55:66"),
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            2,
            &old_kernel_bt_node,
            &one_bt_proc,
        )
        .expect("still knows BT MAC for Luna when serial is known");
        assert_eq!(two_pads.hidraw_path, None);
        assert_eq!(two_pads.bt_address.as_deref(), Some("11:22:33:44:55:66"));
    }

    #[test]
    fn pad2_without_serial_never_steals_pad1_usb_hidraw() {
        let usb_only_nodes = vec![HidrawNodeInfo {
            path: "/dev/hidraw0".into(),
            bus: BusKind::Usb,
            vendor: SONY_VENDOR_ID,
            product: DUALSENSE_EDGE_PRODUCT_ID,
            uniq: Some("aa:bb:cc:dd:ee:ff".into()),
            usb_path: Some("usb-xhci-hcd.1.auto-1".into()),
        }];
        let two_pad_proc = parse_proc_input_dualsense(PROC_SAMPLE);

        // Pad 2 has no SDL path/serial while 2 DualSense pads are connected: must return None!
        assert_eq!(
            match_dualsense(
                None,
                None,
                SONY_VENDOR_ID,
                DUALSENSE_PRODUCT_ID,
                2,
                &usb_only_nodes,
                &two_pad_proc,
            ),
            None
        );
    }

    #[test]
    fn non_sony_controller_never_matches_dualsense_even_with_mac_serial() {
        // Third-party PS5-type controller (e.g. Razer/Victrix/Nacon, vendor != 0x054C).
        assert_eq!(
            match_dualsense(None, Some("aa:bb:cc:dd:ee:ff"), 0x1532, 0x1008, 1, &[], &[],),
            None
        );
        // Unknown vendor 0 is also rejected: only Sony VID + DualSense PID get reports.
        assert_eq!(
            match_dualsense(None, Some("aa:bb:cc:dd:ee:ff"), 0, 0, 1, &[], &[]),
            None
        );
    }

    #[test]
    fn device_registry_prevents_two_pads_from_claiming_same_hidraw_bt_or_alsa() {
        let reg = DeviceRegistry::new();
        let mut claim1 =
            DeviceRegistry::try_claim_pad(&reg, Some("/dev/hidraw0"), Some("11:22:33:44:55:66"))
                .expect("first pad claims device");
        assert!(claim1.try_claim_alsa_card(2));

        // Second pad cannot claim same hidraw, same BT address (any case/separator), or same ALSA card.
        assert!(DeviceRegistry::try_claim_pad(&reg, Some("/dev/hidraw0"), None).is_none());
        assert!(DeviceRegistry::try_claim_pad(&reg, None, Some("11-22-33-44-55-66")).is_none());
        let mut claim2 =
            DeviceRegistry::try_claim_pad(&reg, Some("/dev/hidraw1"), Some("aa:bb:cc:dd:ee:ff"))
                .expect("distinct second pad succeeds");
        assert!(!claim2.try_claim_alsa_card(2));
        assert!(claim2.try_claim_alsa_card(3));

        // Dropping claim1 releases hidraw0, its BT address, and ALSA card 2.
        drop(claim1);
        let mut reclaimed =
            DeviceRegistry::try_claim_pad(&reg, Some("/dev/hidraw0"), Some("11:22:33:44:55:66"))
                .expect("released device can be claimed again");
        assert!(reclaimed.try_claim_alsa_card(2));
    }

    #[test]
    fn matcher_picks_exact_pad_by_serial_and_never_confuses_two_pads() {
        let nodes = vec![
            HidrawNodeInfo {
                path: "/dev/hidraw0".into(),
                bus: BusKind::Bluetooth,
                vendor: SONY_VENDOR_ID,
                product: DUALSENSE_PRODUCT_ID,
                uniq: Some("11:22:33:44:55:66".into()),
                usb_path: None,
            },
            HidrawNodeInfo {
                path: "/dev/hidraw1".into(),
                bus: BusKind::Usb,
                vendor: SONY_VENDOR_ID,
                product: DUALSENSE_EDGE_PRODUCT_ID,
                uniq: Some("aa:bb:cc:dd:ee:ff".into()),
                usb_path: Some("usb-xhci-hcd.1.auto-1".into()),
            },
        ];
        let proc = parse_proc_input_dualsense(PROC_SAMPLE);

        let bt = match_dualsense(
            Some("/dev/input/event5"),
            Some("11-22-33-44-55-66"),
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            2,
            &nodes,
            &proc,
        )
        .unwrap();
        assert_eq!(bt.bus, BusKind::Bluetooth);
        assert_eq!(bt.hidraw_path.as_deref(), Some("/dev/hidraw0"));
        assert_eq!(bt.bt_address.as_deref(), Some("11:22:33:44:55:66"));

        let usb = match_dualsense(
            Some("/dev/input/event8"),
            Some("AA-BB-CC-DD-EE-FF"),
            SONY_VENDOR_ID,
            DUALSENSE_EDGE_PRODUCT_ID,
            2,
            &nodes,
            &proc,
        )
        .unwrap();
        assert_eq!(usb.bus, BusKind::Usb);
        assert_eq!(usb.hidraw_path.as_deref(), Some("/dev/hidraw1"));
        assert_eq!(usb.usb_path.as_deref(), Some("usb-xhci-hcd.1.auto-1"));

        // Two pads and no serial/event path: refuse to guess rather than driving the wrong pad.
        assert_eq!(
            match_dualsense(
                None,
                None,
                SONY_VENDOR_ID,
                DUALSENSE_PRODUCT_ID,
                2,
                &nodes,
                &proc,
            ),
            None
        );
    }

    #[test]
    fn bt_pad_without_hidraw_in_jail_never_claims_usb_node_with_same_mac() {
        let usb_only_nodes = vec![HidrawNodeInfo {
            path: "/dev/hidraw0".into(),
            bus: BusKind::Usb,
            vendor: SONY_VENDOR_ID,
            product: DUALSENSE_PRODUCT_ID,
            uniq: Some("11:22:33:44:55:66".into()),
            usb_path: Some("usb-xhci-hcd.1.auto-1".into()),
        }];
        let proc = parse_proc_input_dualsense(PROC_SAMPLE);
        let found = match_dualsense(
            Some("/dev/input/event5"),
            Some("11:22:33:44:55:66"),
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            2,
            &usb_only_nodes,
            &proc,
        )
        .unwrap();
        assert_eq!(found.bus, BusKind::Bluetooth);
        assert_eq!(found.hidraw_path, None);
        assert_eq!(found.bt_address.as_deref(), Some("11:22:33:44:55:66"));
    }

    #[test]
    fn parse_usb_path_strips_input_suffix() {
        assert_eq!(
            parse_usb_path("usb-xhci-hcd.1.auto-1/input3").as_deref(),
            Some("usb-xhci-hcd.1.auto-1")
        );
        assert_eq!(parse_usb_path("").as_deref(), None);
    }
}
