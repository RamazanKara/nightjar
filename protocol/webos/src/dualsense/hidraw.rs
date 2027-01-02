//! Linux `/dev/hidraw*` access and `/proc/bus/input/devices` matching for DualSense controllers
//! inside LG webOS app jails.
//!
//! Ported from Aurora TV (`dualsense_hid.c`, GuiDev1994/aurora-tv, GPL-3.0) and Punktfunk
//! `client-webos` (`src/platform/webos/hidraw.rs`, `src/platform/webos/dualsense.rs`,
//! Copyright (c) 2026 unom - Enrico Bühler, MIT OR Apache-2.0), changed by Rubylight, 2027-01-02:
//! uses hardcoded Linux hidraw ioctls without kernel headers, strictly matches multi-controller
//! serial/MAC/handler identities so two DualSense pads never collide, supports both USB and
//! Bluetooth hidraw plus Bluetooth address lookup when Bluetooth hidraw nodes are absent from the
//! jail, and exposes a pure trait for fake-hidraw unit tests.

use std::ffi::CString;
use std::path::Path;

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// An open read-write `/dev/hidrawN` descriptor (`O_RDWR | O_NONBLOCK | O_CLOEXEC`).
pub struct RealHidraw {
    fd: libc::c_int,
    path: String,
}

impl RealHidraw {
    /// Opens `path` read-write and verifies via `HIDIOCGRAWINFO` that it is a Sony DualSense /
    /// DualSense Edge on USB or Bluetooth.
    pub fn open_dualsense(path: &str) -> Option<(Self, HidrawNodeInfo)> {
        let c_path = CString::new(path).ok()?;
        // SAFETY: `c_path` is a valid NUL-terminated path.
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return None;
        }
        let handle = Self {
            fd,
            path: path.to_owned(),
        };
        let info = handle.probe_info()?;
        Some((handle, info))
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
        let uniq = self.read_string_ioctl(HIDIOCGRAWUNIQ_128);
        let usb_path = (bus == BusKind::Usb)
            .then(|| self.read_string_ioctl(HIDIOCGRAWPHYS_128))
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
        let mut n = unsafe { libc::write(self.fd, report.as_ptr().cast(), report.len()) };
        if n < 0 {
            let err = last_errno();
            if err == libc::EAGAIN && wait_ms > 0 {
                let mut pfd = libc::pollfd {
                    fd: self.fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: `pfd` points to a single valid `pollfd`.
                if unsafe { libc::poll(&raw mut pfd, 1, wait_ms) } > 0 {
                    // SAFETY: retrying write on open `self.fd`.
                    n = unsafe { libc::write(self.fd, report.as_ptr().cast(), report.len()) };
                }
            }
        }
        if n == report.len() as isize {
            HidWriteOutcome::Written
        } else if n < 0 {
            let err = last_errno();
            if err == libc::EAGAIN || err == libc::EINTR {
                HidWriteOutcome::Busy
            } else {
                HidWriteOutcome::Error(err)
            }
        } else {
            HidWriteOutcome::Error(libc::EIO)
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

/// Pure matcher that selects the right DualSense transport and hidraw node for one SDL controller
/// given probed `/dev/hidraw*` nodes and `/proc/bus/input/devices` records.
pub fn match_dualsense(
    sdl_path: Option<&str>,
    sdl_serial: Option<&str>,
    sdl_vendor: u16,
    sdl_product: u16,
    nodes: &[HidrawNodeInfo],
    proc_records: &[ProcInputRecord],
) -> Option<DiscoveredPad> {
    let wanted_serial = sdl_serial.map(normalize_serial).filter(|s| !s.is_empty());

    // 1. Direct `/dev/hidrawN` path from SDL_GameControllerPath.
    if let Some(path) = sdl_path.filter(|p| p.starts_with("/dev/hidraw"))
        && let Some(node) = nodes.iter().find(|n| n.path == path)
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
        let mut serial_nodes: Vec<&HidrawNodeInfo> = nodes
            .iter()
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
            // If proc says Bluetooth and no BT hidraw node exists (e.g. webOS 10.3 jail), do NOT
            // accidentally claim a USB hidraw node that happens to report the same BT MAC in Uniq!
            if rec.bus == BusKind::Bluetooth {
                return Some(DiscoveredPad {
                    bus: BusKind::Bluetooth,
                    vendor: rec.vendor,
                    product: rec.product,
                    hidraw_path: None,
                    bt_address: rec
                        .uniq
                        .as_deref()
                        .and_then(format_mac_colon)
                        .or_else(|| sdl_serial.and_then(format_mac_colon)),
                    usb_path: None,
                });
            }
        }
        if let Some(node) = serial_nodes.drain(..).next() {
            return Some(discovered_from_node(node, sdl_serial));
        }
    }

    // 4. Proc record exists for Bluetooth without any hidraw node in the jail.
    if let Some(rec) = proc_for_serial
        && rec.bus == BusKind::Bluetooth
    {
        return Some(DiscoveredPad {
            bus: BusKind::Bluetooth,
            vendor: rec.vendor,
            product: rec.product,
            hidraw_path: None,
            bt_address: rec
                .uniq
                .as_deref()
                .and_then(format_mac_colon)
                .or_else(|| sdl_serial.and_then(format_mac_colon)),
            usb_path: None,
        });
    }

    // 5. Unambiguous single-pad fallbacks (only when there is one candidate, never guessing
    // between two DualSense controllers).
    if let Some(rec) = proc_for_serial {
        let same_bus: Vec<&HidrawNodeInfo> = nodes
            .iter()
            .filter(|n| {
                n.bus == rec.bus
                    && n.uniq
                        .as_deref()
                        .map(normalize_serial)
                        .is_none_or(|u| u.is_empty())
            })
            .collect();
        if same_bus.len() == 1 {
            return Some(discovered_from_node(same_bus[0], sdl_serial));
        }
    }

    if effective_serial.is_none() {
        if nodes.len() == 1 {
            return Some(discovered_from_node(&nodes[0], sdl_serial));
        }
        // Single Bluetooth DualSense in `/proc/bus/input/devices` with no hidraw nodes at all.
        let mut bt_macs: Vec<(u16, u16, String)> = proc_records
            .iter()
            .filter(|r| r.bus == BusKind::Bluetooth)
            .filter_map(|r| Some((r.vendor, r.product, format_mac_colon(r.uniq.as_deref()?)?)))
            .collect();
        bt_macs.sort_unstable();
        bt_macs.dedup();
        if bt_macs.len() == 1 && nodes.is_empty() {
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

    // 6. Last resort: SDL gave a MAC serial on a Bluetooth pad whose hidraw is hidden in the jail
    // and `/proc/bus/input/devices` was unreadable.
    if nodes.is_empty()
        && proc_records.is_empty()
        && let Some(addr) = sdl_serial.and_then(format_mac_colon)
    {
        return Some(DiscoveredPad {
            bus: BusKind::Bluetooth,
            vendor: if sdl_vendor != 0 {
                sdl_vendor
            } else {
                SONY_VENDOR_ID
            },
            product: if is_dualsense_pid(sdl_product) {
                sdl_product
            } else {
                nightjar_desktop_config::dualsense_reports::DUALSENSE_PRODUCT_ID
            },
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

/// Scans `/dev/hidraw0..15` and `/proc/bus/input/devices` on the live system and opens the
/// matched hidraw node (if any) for one DualSense controller.
pub fn discover_live(
    sdl_path: Option<&str>,
    sdl_serial: Option<&str>,
    sdl_vendor: u16,
    sdl_product: u16,
) -> Option<(DiscoveredPad, Option<RealHidraw>)> {
    let mut opened = Vec::new();
    let mut infos = Vec::new();

    // Try SDL's exact hidraw path first if present.
    if let Some(path) = sdl_path.filter(|p| p.starts_with("/dev/hidraw"))
        && let Some((handle, info)) = RealHidraw::open_dualsense(path)
    {
        let discovered = discovered_from_node(&info, sdl_serial);
        return Some((discovered, Some(handle)));
    }

    for i in 0..MAX_HIDRAW_NODES {
        let candidate = format!("/dev/hidraw{i}");
        if !Path::new(&candidate).exists() {
            continue;
        }
        if let Some((handle, info)) = RealHidraw::open_dualsense(&candidate) {
            infos.push(info);
            opened.push(handle);
        }
    }

    let proc_records = std::fs::read_to_string("/proc/bus/input/devices")
        .map(|text| parse_proc_input_dualsense(&text))
        .unwrap_or_default();

    let discovered = match_dualsense(
        sdl_path,
        sdl_serial,
        sdl_vendor,
        sdl_product,
        &infos,
        &proc_records,
    )?;

    let handle = discovered
        .hidraw_path
        .as_deref()
        .and_then(|path| opened.into_iter().find(|h| h.path == path));
    Some((discovered, handle))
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
                &nodes,
                &proc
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
