//! What is plugged in here, for the list "USB devices" and the question about a new one: every device
//! with what is known of it without opening it, what this system needs before it lends it, and what it
//! asks each time. [`Watch`] looks once a second whether anything changed, which costs a few reads (on
//! Windows none: it tells), and only then reads the devices themselves, on its own thread. It runs only
//! while somebody would be asked or looks at the list.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use nightjar_desktop_usb::plugged_in;
use nightjar_policy::usb_devices::{Facts, SETTLED_MS};
use rusb::UsbContext;

use super::{Blocked, Local, UsbipdOffer, blocked_message, list_with, open};
use crate::strings::tr;

/// How often the watcher looks whether something was plugged in.
const LOOK: Duration = Duration::from_secs(1);

/// A device plugged in here, with what the list and the question say about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub local: Local,
    pub facts: Facts,
    /// What has to be done on this computer first, once.
    pub needs: Option<String>,
    /// What the system asks when the device is lent.
    pub asks: Option<String>,
}

enum Ask {
    On(bool),
    Look,
}

/// The thread that watches the USB ports. It ends with this.
pub struct Watch {
    asks: Sender<Ask>,
    news: Receiver<Vec<Found>>,
    on: bool,
}

impl Watch {
    pub fn start(waker: crate::hosts::Waker) -> Self {
        let (asks, asked) = channel();
        let (tell, news) = channel();
        // Without its thread the list stays empty, and devices are attached as before.
        let _ = std::thread::Builder::new()
            .name("usb-watch".into())
            .spawn(move || watch(&asked, &tell, &waker));
        Self {
            asks,
            news,
            on: false,
        }
    }

    /// Whether to look at all.
    pub fn set_on(&mut self, on: bool) {
        if self.on != on {
            self.on = on;
            let _ = self.asks.send(Ask::On(on));
        }
    }

    /// Reads the devices anew, for what was done about them elsewhere: a program installed, say.
    pub fn look(&self) {
        let _ = self.asks.send(Ask::Look);
    }

    /// The devices, when they are others than the last time this was asked.
    pub fn news(&self) -> Option<Vec<Found>> {
        self.news.try_iter().last()
    }
}

fn watch(asked: &Receiver<Ask>, tell: &Sender<Vec<Found>>, wake: &crate::hosts::Waker) {
    let (mut on, mut mark, mut told) = (false, None, None);
    // A question is due a moment after something was plugged in, when nothing else wakes the app.
    let mut settled: Option<Instant> = None;
    let mut context = None;
    loop {
        let ask = match (on, settled) {
            (false, None) => asked.recv().map_err(|_| RecvTimeoutError::Disconnected),
            _ => asked.recv_timeout(LOOK),
        };
        match ask {
            Ok(Ask::On(now)) => on = now,
            Ok(Ask::Look) => mark = None,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if settled.is_some_and(|at| Instant::now() >= at) {
            settled = None;
            wake();
        }
        if !on {
            continue;
        }
        if context.is_none() {
            context = rusb::Context::new()
                .inspect_err(|e| eprintln!("nightjar: USB: the ports can't be watched: {e}"))
                .ok();
        }
        let Some(context) = &context else { continue };
        let now = changes(context);
        if mark == Some(now) {
            continue;
        }
        mark = Some(now);
        let found = match found(context) {
            Ok(found) => found,
            Err(e) => {
                eprintln!("nightjar: USB: {e}");
                continue;
            }
        };
        if told.as_ref() != Some(&found) {
            told = Some(found.clone());
            if tell.send(found).is_err() {
                return;
            }
            wake();
            settled = Some(Instant::now() + Duration::from_millis(SETTLED_MS));
        }
    }
}

/// A number that is another one once something was plugged in or out.
#[cfg(target_os = "linux")]
fn changes(_: &rusb::Context) -> u64 {
    let devices = std::path::Path::new(sysfs::DEVICES);
    let mut all: Vec<(std::ffi::OsString, String)> = std::fs::read_dir(devices)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| !name.to_string_lossy().contains(':'))
        .map(|name| {
            let number = devices.join(&name).join("devnum");
            let number = std::fs::read_to_string(number).unwrap_or_default();
            (name, number)
        })
        .collect();
    all.sort();
    hash(&all)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn changes(context: &rusb::Context) -> u64 {
    let mut all: Vec<(u8, u8)> = context
        .devices()
        .map(|devices| {
            devices
                .iter()
                .map(|d| (d.bus_number(), d.address()))
                .collect()
        })
        .unwrap_or_default();
    all.sort_unstable();
    hash(&all)
}

#[cfg(not(windows))]
fn hash(of: &impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

#[cfg(windows)]
fn changes(_: &rusb::Context) -> u64 {
    windows_facts::changes()
}

/// Every device plugged in here, hubs left out.
pub fn found(context: &rusb::Context) -> Result<Vec<Found>, String> {
    #[allow(unused_mut)]
    let mut local = list_with(context)?;
    #[cfg(windows)]
    super::offer_usbipd(&mut local);
    let system = System::read();
    Ok(local
        .into_iter()
        .map(|local| {
            let facts = facts(context, &local, &system);
            let (needs, asks) = step(context, &local, &facts);
            Found {
                local,
                facts,
                needs,
                asks,
            }
        })
        .collect())
}

fn facts(context: &rusb::Context, local: &Local, system: &System) -> Facts {
    let mut facts = Facts {
        vid: local.vid,
        pid: local.pid,
        name: match &local.name {
            name if *name == super::unnamed(local.vid, local.pid) => String::new(),
            name => name.clone(),
        },
        ..Facts::default()
    };
    let device = context
        .devices()
        .ok()
        .and_then(|all| plugged_in(&all, &local.busid, local.vid, local.pid));
    if let Some(device) = device {
        facts.device_class = device.device_descriptor().map_or(0, |d| d.class_code());
        facts.interfaces = device.active_config_descriptor().map_or_else(
            |_| Vec::new(),
            |config| {
                let settings = config
                    .interfaces()
                    .flat_map(|i| i.descriptors().collect::<Vec<_>>());
                settings
                    .map(|s| (s.class_code(), s.sub_class_code(), s.protocol_code()))
                    .collect()
            },
        );
    }
    system.add(local, &mut facts);
    facts
}

/// What the system itself says about its devices, read once for a list.
#[cfg(target_os = "linux")]
struct System {
    /// The block devices this system runs from, with what they are made of.
    disks: Vec<std::path::PathBuf>,
}

#[cfg(target_os = "linux")]
impl System {
    fn read() -> Self {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        Self {
            disks: sysfs::disks(&mounts),
        }
    }

    fn add(&self, local: &Local, facts: &mut Facts) {
        let device = std::path::Path::new(sysfs::DEVICES).join(&local.busid);
        let read = |field: &str| std::fs::read_to_string(device.join(field)).unwrap_or_default();
        facts.built_in = read("removable").trim() == "fixed";
        facts.pen = sysfs::has_pen(&device, 5);
        facts.start_drive = sysfs::holds(&device, &self.disks);
        facts.spare_network = sysfs::network_is_down(&device);
    }
}

/// Windows and macOS: which drive the system started from is not told apart, so while it runs from
/// USB no drive is offered at all.
#[cfg(not(target_os = "linux"))]
struct System {
    from_usb: bool,
    /// The models the system reads as a pen.
    pens: Vec<(u16, u16)>,
}

#[cfg(not(target_os = "linux"))]
impl System {
    fn read() -> Self {
        #[cfg(windows)]
        return Self {
            from_usb: windows_facts::starts_from_usb(),
            pens: windows_facts::pens(),
        };
        #[cfg(not(windows))]
        Self {
            from_usb: starts_from_usb(),
            pens: Vec::new(),
        }
    }

    fn add(&self, local: &Local, facts: &mut Facts) {
        facts.pen = self.pens.contains(&(local.vid, local.pid));
        facts.start_drive = self.from_usb && facts.interfaces.iter().any(|i| i.0 == 0x08);
    }
}

/// Whether macOS runs from a disk on USB, which does not change while it runs.
#[cfg(not(any(target_os = "linux", windows)))]
fn starts_from_usb() -> bool {
    static FROM_USB: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FROM_USB.get_or_init(|| {
        cfg!(target_os = "macos")
            && std::process::Command::new("/usr/sbin/diskutil")
                .args(["info", "/"])
                .stdin(std::process::Stdio::null())
                .output()
                .is_ok_and(|out| on_usb(&String::from_utf8_lossy(&out.stdout)))
    })
}

/// Whether `diskutil info` names USB as the disk's protocol.
#[cfg(any(not(any(target_os = "linux", windows)), test))]
fn on_usb(info: &str) -> bool {
    info.lines()
        .filter_map(|line| line.split_once(':'))
        .any(|(field, value)| field.trim() == "Protocol" && value.trim() == "USB")
}

/// What has to be done here before `local` can be lent, and what the system asks each time.
#[allow(unused_variables, reason = "each system looks at its own part")]
fn step(context: &rusb::Context, local: &Local, facts: &Facts) -> (Option<String>, Option<String>) {
    if let Some(Blocked::NoWinUsb(_)) = &local.blocked {
        return match local.usbipd {
            UsbipdOffer::Shared => (None, None),
            UsbipdOffer::Ready => (None, Some(tr("Windows asks for administrator rights each time.").into())),
            UsbipdOffer::NotInstalled => (Some(tr("Install the free program usbipd-win on this computer. Windows keeps its own driver for the device then.").into()), None),
            UsbipdOffer::None => (blocked_message(local), None),
        };
    }
    #[cfg(target_os = "linux")]
    {
        linux_step(context, local)
    }
    #[cfg(target_os = "macos")]
    {
        // Audio, input, storage and video are macOS's own drivers' until its helper takes them.
        let kept = facts
            .interfaces
            .iter()
            .any(|i| matches!(i.0, 0x01 | 0x03 | 0x08 | 0x0e));
        // SAFETY: getuid only reads.
        let me = unsafe { libc::getuid() };
        let allowed =
            nightjar_desktop_usb::helper::Layout::system().allows(me, (local.vid, local.pid));
        (
            None,
            (kept && !allowed)
                .then(|| tr("macOS asks for your password, once for this model.").into()),
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        (None, None)
    }
}

#[cfg(target_os = "linux")]
fn linux_step(context: &rusb::Context, local: &Local) -> (Option<String>, Option<String>) {
    use crate::usb_linux::{Missing, System};
    let system = System::real();
    let node = context
        .devices()
        .ok()
        .and_then(|all| plugged_in(&all, &local.busid, local.vid, local.pid))
        .map(|d| format!("/dev/bus/usb/{:03}/{:03}", d.bus_number(), d.address()));
    if !local.kernel && node.as_deref().is_some_and(sysfs::may_write) {
        return (None, None);
    }
    match system.missing() {
        None if system.allows_unattended() => (None, None),
        None => (None, Some(tr("Linux asks for your password each time.").into())),
        Some(Missing::Flatpak) => (Some(tr("No permission to open the device. Add a udev rule that gives your user access to it.").into()), None),
        Some(_) => (Some(tr("Linux keeps the device for itself. Install your distribution’s usbip package, or add a udev rule that gives your user access to it.").into()), None),
    }
}

/// Has the system allow `local` now, so that it asks nothing when the device is needed: macOS asks for
/// the password once for a model. The device comes straight back.
pub fn prepare(local: &Local) -> Result<(), String> {
    open(local, true, &|| true).map(|device| device.close())
}

/// What Linux says about a device beyond its descriptors.
#[cfg(target_os = "linux")]
mod sysfs {
    use std::path::{Path, PathBuf};

    pub const DEVICES: &str = "/sys/bus/usb/devices";
    /// `BTN_TOOL_PEN`, in the 64-bit words a key bitmap is written in, the highest first.
    const PEN: usize = 0x140;

    pub fn may_write(node: &str) -> bool {
        let Ok(node) = std::ffi::CString::new(node) else {
            return false;
        };
        // SAFETY: a C string that lives over the call.
        unsafe { libc::access(node.as_ptr(), libc::W_OK) == 0 }
    }

    /// Whether an input device under `at` is a pen.
    pub fn has_pen(at: &Path, deep: usize) -> bool {
        if std::fs::read_to_string(at.join("capabilities/key")).is_ok_and(|keys| is_pen(&keys)) {
            return true;
        }
        deep > 0
            && std::fs::read_dir(at)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    // Links lead out of the device.
                    entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && has_pen(&entry.path(), deep - 1)
                })
    }

    pub fn is_pen(keys: &str) -> bool {
        let word = keys.split_whitespace().rev().nth(PEN / 64);
        word.and_then(|word| u64::from_str_radix(word, 16).ok())
            .is_some_and(|word| word >> (PEN % 64) & 1 == 1)
    }

    /// The disks behind the places this system runs from, encrypted and joined ones followed down.
    pub fn disks(mounts: &str) -> Vec<PathBuf> {
        let mut disks = Vec::new();
        for line in mounts.lines() {
            let Some((place, source)) = line.split_once(" - ") else {
                continue;
            };
            let place = place.split(' ').nth(4).unwrap_or_default();
            let source = source.split(' ').nth(1).unwrap_or_default();
            let system = [
                "/",
                "/usr",
                "/var",
                "/etc",
                "/home",
                "/nix",
                "/boot",
                "/boot/efi",
                "/efi",
            ];
            if system.contains(&place)
                && let Ok(node) = std::fs::canonicalize(source)
                && let Some(name) = node.file_name()
            {
                below(&Path::new("/sys/class/block").join(name), &mut disks);
            }
        }
        disks
    }

    fn below(block: &Path, disks: &mut Vec<PathBuf>) {
        let Ok(real) = std::fs::canonicalize(block) else {
            return;
        };
        if disks.contains(&real) {
            return;
        }
        let made_of = std::fs::read_dir(real.join("slaves"));
        disks.push(real);
        for part in made_of.into_iter().flatten().flatten() {
            below(&part.path(), disks);
        }
    }

    /// Whether one of `disks` sits on the USB device at `device`.
    pub fn holds(device: &Path, disks: &[PathBuf]) -> bool {
        std::fs::canonicalize(device)
            .is_ok_and(|real| disks.iter().any(|disk| disk.starts_with(&real)))
    }

    /// Whether the device is a network adapter of which nothing is up.
    pub fn network_is_down(device: &Path) -> bool {
        let Ok(real) = std::fs::canonicalize(device) else {
            return false;
        };
        let mut adapters = std::fs::read_dir("/sys/class/net")
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|net| {
                std::fs::canonicalize(net.join("device")).is_ok_and(|at| at.starts_with(&real))
            })
            .peekable();
        adapters.peek().is_some()
            && adapters.all(|net| {
                std::fs::read_to_string(net.join("operstate"))
                    .is_ok_and(|state| state.trim() == "down")
            })
    }
}

/// What Windows says about its devices.
#[cfg(windows)]
mod windows_facts {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Once, OnceLock};

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0,
        CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
        CR_SUCCESS, HCMNOTIFICATION,
    };
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::UI::Input::{
        GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RID_DEVICE_INFO,
        RIDI_DEVICEINFO, RIM_TYPEHID,
    };
    use windows::core::{GUID, PCWSTR};

    const USB_DEVICE: GUID = GUID::from_u128(0xa5dcbf10_6530_11d2_901f_00c04fb951ed);

    /// How often Windows said that a USB device came or went.
    static CHANGES: AtomicU64 = AtomicU64::new(0);

    unsafe extern "system" fn changed(
        _: HCMNOTIFICATION,
        _: *const c_void,
        _: CM_NOTIFY_ACTION,
        _: *const CM_NOTIFY_EVENT_DATA,
        _: u32,
    ) -> u32 {
        CHANGES.fetch_add(1, Ordering::AcqRel);
        0
    }

    pub fn changes() -> u64 {
        static ASKED: Once = Once::new();
        ASKED.call_once(|| {
            let filter = CM_NOTIFY_FILTER {
                cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                u: CM_NOTIFY_FILTER_0 {
                    DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                        ClassGuid: USB_DEVICE,
                    },
                },
                ..Default::default()
            };
            let mut handle = HCMNOTIFICATION::default();
            // SAFETY: a filter of the size it says; the callback lives as long as the program, which
            // is as long as this stays registered.
            let asked =
                unsafe { CM_Register_Notification(&filter, None, Some(changed), &mut handle) };
            if asked != CR_SUCCESS {
                eprintln!(
                    "nightjar: USB: Windows does not tell about new devices: {}",
                    asked.0
                );
            }
        });
        CHANGES.load(Ordering::Acquire)
    }

    /// The models Windows reads as a pen (HID usage page 0x0D, usage 0x02).
    pub fn pens() -> Vec<(u16, u16)> {
        let size = size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut count = 0;
        // SAFETY: without a list only the number of devices is written.
        unsafe { GetRawInputDeviceList(None, &mut count, size) };
        let mut all = vec![RAWINPUTDEVICELIST::default(); count as usize];
        // SAFETY: the list has room for `count`.
        let got = unsafe { GetRawInputDeviceList(Some(all.as_mut_ptr()), &mut count, size) };
        all.truncate(if got == u32::MAX { 0 } else { got as usize });
        all.iter()
            .filter(|device| device.dwType == RIM_TYPEHID)
            .filter_map(|device| {
                let mut info = RID_DEVICE_INFO {
                    cbSize: size_of::<RID_DEVICE_INFO>() as u32,
                    ..Default::default()
                };
                let mut size = info.cbSize;
                let to = Some((&raw mut info).cast());
                // SAFETY: `info` has the size it says, and a HID device fills its `hid`.
                let hid = unsafe {
                    let got = GetRawInputDeviceInfoW(
                        Some(device.hDevice),
                        RIDI_DEVICEINFO,
                        to,
                        &mut size,
                    );
                    if got == u32::MAX || got == 0 {
                        return None;
                    }
                    info.Anonymous.hid
                };
                (hid.usUsagePage == 0x0d && hid.usUsage == 0x02)
                    .then_some((hid.dwVendorId as u16, hid.dwProductId as u16))
            })
            .collect()
    }

    /// Whether Windows runs from a disk on USB, which does not change while it runs.
    pub fn starts_from_usb() -> bool {
        const STORAGE_QUERY_PROPERTY: u32 = 0x002d_1400;
        const BUS_TYPE: usize = 28;
        const USB: u32 = 7;
        static FROM_USB: OnceLock<bool> = OnceLock::new();
        *FROM_USB.get_or_init(|| {
            let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
            let path: Vec<u16> = format!(r"\\.\{drive}").encode_utf16().chain([0]).collect();
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
            let (none, open) = (FILE_FLAGS_AND_ATTRIBUTES(0), OPEN_EXISTING);
            // SAFETY: a path that ends with 0, opened for questions only.
            let volume =
                unsafe { CreateFileW(PCWSTR(path.as_ptr()), 0, share, None, open, none, None) };
            let Ok(volume) = volume else { return false };
            // The device property, as a standard query.
            let query = [0u32; 3];
            let mut says = [0u8; 1024];
            let mut length = 0;
            // SAFETY: both buffers have the sizes given, and the handle is open.
            let asked = unsafe {
                let asked = DeviceIoControl(
                    volume,
                    STORAGE_QUERY_PROPERTY,
                    Some(query.as_ptr().cast()),
                    size_of_val(&query) as u32,
                    Some(says.as_mut_ptr().cast()),
                    says.len() as u32,
                    Some(&mut length),
                    None,
                );
                let _ = CloseHandle(volume);
                asked
            };
            let bus = says[BUS_TYPE..BUS_TYPE + 4]
                .try_into()
                .map_or(0, u32::from_le_bytes);
            asked.is_ok() && length as usize >= BUS_TYPE + 4 && bus == USB
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_that_runs_from_usb_is_known_by_its_disk() {
        let info = |protocol| {
            format!("   Device Node: /dev/disk3s1\n   Protocol:                  {protocol}\n")
        };
        assert!(on_usb(&info("USB")));
        assert!(!on_usb(&info("Apple Fabric")) && !on_usb(""));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pen_is_told_from_a_mouse_by_its_keys() {
        // A tablet's pen (BTN_TOOL_PEN, BTN_TOUCH and its buttons), and a mouse.
        assert!(sysfs::is_pen("1c03 0 0 0 0 0\n"));
        assert!(!sysfs::is_pen("1f0000 0 0 0 0\n"));
        assert!(!sysfs::is_pen(""));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_disk_the_system_runs_from_stays() {
        let root = std::env::temp_dir().join(format!("nightjar-usb-disk-{}", std::process::id()));
        let usb = root.join("usb1/1-4");
        let disk = usb.join("host6/block/sda/sda2");
        std::fs::create_dir_all(&disk).unwrap();
        let disks = [std::fs::canonicalize(&disk).unwrap()];
        assert!(sysfs::holds(&usb, &disks));
        std::fs::create_dir_all(root.join("usb1/1-5")).unwrap();
        assert!(!sysfs::holds(&root.join("usb1/1-5"), &disks));
        std::fs::remove_dir_all(&root).unwrap();
        // Only what the system runs from counts, not every mounted disk.
        let mounts = "36 35 98:0 / /mnt/stick rw - ext4 /dev/sda1 rw\n";
        assert!(sysfs::disks(mounts).is_empty());
    }

    /// The devices of the computer the test runs on, by hand: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints what is plugged in"]
    fn what_is_plugged_in_here() {
        let context = rusb::Context::new().unwrap();
        for found in found(&context).unwrap() {
            let device = nightjar_policy::usb_devices::device(&found.facts);
            println!(
                "{:?} {:?} {}: needs {:?}, asks {:?}, {:?}",
                device.kind, device.way, device.name, found.needs, found.asks, found.facts
            );
        }
    }
}
