//! USB forwarding: the devices plugged into this PC, which the user attaches to
//! the host from the stream controls. On Windows non-isochronous devices go through libusb and
//! WinUSB isochronous devices go directly through Microsoft's inbox `winusb.dll` ([`winusb`]),
//! requiring no driver beyond WinUSB ([`usb_winusb`](crate::usb_winusb) names any other driver so
//! the picker explains why). On Linux isochronous devices prefer the kernel's USB/IP server
//! ([`usb_linux`](crate::usb_linux)) when available and fall back to libusb's asynchronous
//! isochronous transfers ([`nightjar_desktop_usb::iso`]) otherwise; macOS serves all devices
//! through libusb, as root for one of its own drivers' ([`usb_macos_root`](crate::usb_macos_root)).
//! The picker names each device without opening it: from Windows' device list, Linux's sysfs or
//! macOS's I/O Registry ([`usb_macos`](crate::usb_macos)).
//! A Linux device libusb may not open goes to the kernel's USB/IP server instead when the user
//! attaches it by hand (or automatically when polkit authorizes it without a password prompt); a
//! macOS device its driver keeps from libusb goes to a helper that runs as root, which is
//! installed and allowed each device behind macOS's password prompt, once, and takes the device
//! without one after that, for the automatic attach too ([`auto`]); a
//! Windows device another driver holds goes through usbipd-win when the user asks for it, or
//! automatically when it is already shared in usbipd-win (`usb_windows`). A controller being
//! forwarded pauses as a gamepad ([`usb_arbitration`](crate::usb_arbitration)).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nightjar_core::control::SendError;
use nightjar_core::http::native_api::usb::UsbHostState;
use nightjar_core::http::{Availability, Feature, HostCapabilities, NativeCapabilities, Reason};
use nightjar_core::usb::{AttachError, Attachment, Forwarder, Phase, UsbDevice, UsbReason, UsbState};
#[cfg(any(windows, target_os = "linux"))]
use rusb::TransferType;
use nightjar_policy::usb_devices::{self, Answers, Kind, Stand};
use rusb::UsbContext;

use crate::strings::{en, tr, trf};
use crate::usb_arbitration::is_known_controller_vendor;

mod ahead;
mod auto;
pub mod plugged;
mod winusb;

// The devices themselves, through libusb: a crate of its own, which macOS's root helper is
// built from without the rest of Nightjar.
pub use nightjar_desktop_usb::busid;
use nightjar_desktop_usb::{iso, libusb, plugged_in};

pub use ahead::{takes_ahead, Along, Coming};
pub use auto::auto_key;
#[cfg(target_os = "macos")]
pub(crate) use auto::note_password_asked;
#[cfg(target_os = "linux")]
pub(crate) use auto::note_password_failed;
#[cfg(test)]
pub(crate) use auto::password_failures;

const CLASS_HUB: u8 = 9;

/// Transport backend chosen for an unblocked USB device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Each OS target constructs only its own transport variants outside tests.
pub(crate) enum Backend {
    /// libusb (control, bulk, interrupt, and async isochronous transfers via [`iso`]).
    Libusb,
    /// Windows inbox `winusb.dll` (control, bulk, interrupt, and isochronous via [`winusb`]).
    WinUsbIso,
    /// Linux kernel `usbip-host` server ([`usb_linux`](crate::usb_linux)).
    LinuxKernel,
}

/// Platform capabilities relevant to choosing a USB forwarding transport backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Each OS target constructs only its own platform variant outside tests.
pub(crate) enum Platform {
    Windows { uses_winusb: bool },
    Linux { has_kernel_usbip: bool },
    MacOs,
}

/// Selects the USB transport for an unblocked device. Isochronous devices are supported on all
/// desktop platforms without blocking: Windows inbox WinUSB uses [`Backend::WinUsbIso`], Linux
/// prefers `usbip-host` when available and falls back to [`Backend::Libusb`], and macOS uses
/// [`Backend::Libusb`].
#[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
pub(crate) fn select_backend(platform: Platform, isochronous: bool) -> Backend {
    match platform {
        Platform::Windows { uses_winusb } if isochronous && uses_winusb => Backend::WinUsbIso,
        Platform::Linux { has_kernel_usbip } if isochronous && has_kernel_usbip => Backend::LinuxKernel,
        _ => Backend::Libusb,
    }
}

/// Why a device plugged in here can't be forwarded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// Windows has another driver on it (the driver services, as Windows names them).
    NoWinUsb(String),
}

impl Blocked {
    pub fn message(&self) -> String {
        match self {
            Self::NoWinUsb(driver) => trf("No WinUSB driver ({}). Install WinUSB for this device, for example with Zadig, to forward it. Windows can’t use it here while WinUSB has it.", &[driver]),
        }
    }
}

/// What usbipd-win can do for a device Windows has another driver on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UsbipdOffer {
    /// Nothing: the device opens without it, or usbipd-win doesn't list it.
    #[default]
    None,
    /// usbipd-win isn't installed; it would forward the device with Windows' driver left on.
    NotInstalled,
    /// usbipd-win lists it, not yet shared: forwarding needs Windows' administrator prompt.
    Ready,
    /// usbipd-win lists it and it is already shared (`usbipd bind`): forwarding needs no
    /// administrator prompt, so automatic attach can forward it too.
    Shared,
}

impl UsbipdOffer {
    /// Whether the user can forward this device through usbipd-win.
    pub fn available(self) -> bool {
        matches!(self, Self::Ready | Self::Shared)
    }

    /// Whether usbipd-win already shares this device (no administrator prompt needed).
    pub fn is_shared(self) -> bool {
        self == Self::Shared
    }
}

/// A device plugged in here, as the picker shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub busid: String,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub blocked: Option<Blocked>,
    /// Linux's usbip-host serves it, not libusb: it has isochronous endpoints.
    pub kernel: bool,
    /// Windows: what usbipd-win can do for it while another driver has it.
    pub usbipd: UsbipdOffer,
}

/// Why `local` can't be forwarded as it is, with what usbipd-win would change about that.
pub fn blocked_message(local: &Local) -> Option<String> {
    let blocked = local.blocked.as_ref()?.message();
    Some(match (&local.usbipd, local.blocked.as_ref()?) {
        (UsbipdOffer::NotInstalled, _) => format!("{blocked} {}", tr("Install the free program usbipd-win on this computer. Windows keeps its own driver for the device then.")),
        (UsbipdOffer::Ready | UsbipdOffer::Shared, Blocked::NoWinUsb(driver)) => trf("Another driver has this device ({}). Forward it with usbipd-win, which leaves that driver on it, or install WinUSB for it.", &[driver]),
        _ => blocked,
    })
}

/// The hub ports in Linux's busid (`1-2.4` is 2, 4).
pub fn ports_of(busid: &str) -> Vec<u8> {
    busid.split_once('-').map(|(_, ports)| ports.split('.').filter_map(|p| p.parse().ok()).collect()).unwrap_or_default()
}

#[cfg(any(windows, target_os = "linux"))]
fn has_isochronous(config: &rusb::ConfigDescriptor) -> bool {
    config.interfaces().flat_map(|i| i.descriptors().collect::<Vec<_>>()).any(|setting| setting.endpoint_descriptors().any(|e| e.transfer_type() == TransferType::Isochronous))
}

/// A device's name from the vendor and product strings it reported: the product, after the
/// vendor unless it starts with it already.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn full_name(maker: Option<String>, product: Option<String>) -> Option<String> {
    match (maker, product) {
        (Some(maker), Some(product)) if !product.starts_with(&maker) => Some(format!("{maker} {product}")),
        (_, Some(product)) => Some(product),
        (maker, None) => maker,
    }
}

/// `name` as it goes to the PC, which takes at most
/// [`MAX_NAME_BYTES`](rubylight_protocol::usb::MAX_NAME_BYTES) of it and refuses an attach with
/// more. A device's own vendor and product strings can be longer together: such a name is cut
/// at a character for the PC, and the list here keeps it whole.
fn sent_name(name: &str) -> &str {
    let mut end = name.len().min(rubylight_protocol::usb::MAX_NAME_BYTES);
    while !name.is_char_boundary(end) { end -= 1; }
    name[..end].trim_end()
}

#[cfg(target_os = "linux")]
fn sysfs_name(busid: &str) -> Option<String> {
    let read = |field: &str| std::fs::read_to_string(format!("/sys/bus/usb/devices/{busid}/{field}")).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    full_name(read("manufacturer"), read("product"))
}

/// The devices plugged in here, hubs left out, without opening any of them; on Windows, with
/// what usbipd-win can do for those another driver has.
pub fn list() -> Result<Vec<Local>, String> {
    let context = rusb::Context::new().map_err(|e| trf("USB devices could not be listed: {}", &[&e]))?;
    #[allow(unused_mut)]
    let mut local = list_with(&context)?;
    #[cfg(windows)]
    offer_usbipd(&mut local);
    Ok(local)
}

/// Classifies what usbipd-win can do for a Windows device based on its `usbipd state` entry.
#[cfg(any(windows, test))]
fn usbipd_offer_for(device: Option<&crate::usb_windows::StateDevice>) -> UsbipdOffer {
    match device.filter(|d| d.busid().is_some()) {
        Some(d) if d.shared() => UsbipdOffer::Shared,
        Some(_) => UsbipdOffer::Ready,
        None => UsbipdOffer::None,
    }
}

/// Marks the devices another driver has that usbipd-win could forward. Runs `usbipd state` only
/// when there is such a device and usbipd-win is installed.
#[cfg(windows)]
fn offer_usbipd(local: &mut [Local]) {
    let blocked = |l: &Local| matches!(l.blocked, Some(Blocked::NoWinUsb(_)));
    if !local.iter().any(blocked) { return; }
    let Some(cli) = crate::usb_windows::Cli::find() else {
        local.iter_mut().filter(|l| blocked(l)).for_each(|l| l.usbipd = UsbipdOffer::NotInstalled);
        return;
    };
    use crate::usb_windows::Usbipd;
    let (state, nodes) = match (cli.state(), crate::usb_winusb::nodes()) {
        (Ok(state), Ok(nodes)) => (state, nodes),
        (Err(e), _) | (_, Err(e)) => return eprintln!("nightjar: USB: {e}"),
    };
    for device in local.iter_mut().filter(|l| blocked(l)) {
        // Only a device Nightjar can tell from every other: one Windows node at its port.
        let ids = crate::usb_winusb::instance_ids(&nodes, device.vid, device.pid, &ports_of(&device.busid));
        if let [id] = ids.as_slice() {
            device.usbipd = usbipd_offer_for(crate::usb_windows::find(&state, id));
        }
    }
}

/// What the list calls a device that reported no name.
fn unnamed(vid: u16, pid: u16) -> String {
    format!("USB device {vid:04x}:{pid:04x}")
}

/// macOS gives no other program a handle to a device one has captured, so libusb leaves out
/// what Nightjar's own helper has ([`usb_macos_root`](crate::usb_macos_root)) though it is
/// plugged in: the devices at `held` (bus ids) that macOS still has in its registry (`nodes`)
/// and `listed` lacks. Without them an attached device has no row to detach it with, and the
/// automatic attach forgets that the device had its attach ([`auto`]).
#[cfg(any(target_os = "macos", test))]
fn held_by_helper(nodes: &[crate::usb_macos::Node], held: &[String], listed: &[Local]) -> Vec<Local> {
    let mut more: Vec<Local> = Vec::new();
    for node in nodes {
        let Some(at) = crate::usb_macos::busid(node.location) else { continue };
        if !held.contains(&at) || listed.iter().chain(&more).any(|local| local.busid == at) { continue; }
        let name = node.name.clone().unwrap_or_else(|| unnamed(node.vid, node.pid));
        more.push(Local { busid: at, vid: node.vid, pid: node.pid, name, blocked: None, kernel: false, usbipd: UsbipdOffer::None });
    }
    more
}

/// Enumerates devices using a caller-owned `rusb::Context` so background polling avoids
/// creating a fresh context and hotplug thread on every tick.
fn list_with(context: &rusb::Context) -> Result<Vec<Local>, String> {
    let devices = context.devices().map_err(|e| trf("USB devices could not be listed: {}", &[&e]))?;
    #[cfg(windows)]
    let nodes = crate::usb_winusb::nodes()?;
    #[cfg(target_os = "linux")]
    let missing = crate::usb_linux::System::real().missing();
    #[cfg(target_os = "macos")]
    let nodes = crate::usb_macos::nodes();
    let mut out = Vec::new();
    for device in devices.iter() {
        let Ok(descriptor) = device.device_descriptor() else { continue };
        let ports = device.port_numbers().unwrap_or_default();
        if descriptor.class_code() == CLASS_HUB || ports.is_empty() { continue; }
        let (vid, pid) = (descriptor.vendor_id(), descriptor.product_id());
        let busid = busid(device.bus_number(), &ports);
        #[cfg(windows)]
        let (name, blocked) = (
            crate::usb_winusb::description(&nodes, vid, pid, &ports),
            crate::usb_winusb::blocked(&nodes, vid, pid, &ports).map(Blocked::NoWinUsb),
        );
        #[cfg(target_os = "linux")]
        let (name, blocked) = (sysfs_name(&busid), None);
        #[cfg(target_os = "macos")]
        let (name, blocked) = (crate::usb_macos::name(&nodes, vid, pid, device.bus_number(), &ports), None);
        #[cfg(target_os = "linux")]
        let kernel = {
            let isochronous = device.active_config_descriptor().is_ok_and(|c| has_isochronous(&c));
            select_backend(Platform::Linux { has_kernel_usbip: missing.is_none() }, isochronous)
                == Backend::LinuxKernel
        };
        #[cfg(not(target_os = "linux"))]
        let kernel = false;
        let name = name.unwrap_or_else(|| unnamed(vid, pid));
        out.push(Local { busid, vid, pid, name, blocked, kernel, usbipd: UsbipdOffer::None });
    }
    #[cfg(target_os = "macos")]
    {
        let held = held_by_helper(&nodes, &crate::usb_macos_root::held(), &out);
        out.extend(held);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.busid.cmp(&b.busid)));
    Ok(out)
}

/// Opens `local` and claims every interface, for [`nightjar_core::usb::Forwarder::attach`].
/// `by_hand`: the user started this attach, so Linux's USB/IP server, behind a password prompt,
/// may take a device that goes there first ([`kernel_by_hand`]) or one libusb is refused
/// ([`open_or_kernel`]). macOS's helper takes one libusb is refused either way; the prompt that
/// allows it the device, the first time, says which it was, and goes away when the attach is no
/// longer `wanted` (the stream ended while it was up).
pub fn open(local: &Local, by_hand: bool, wanted: &dyn Fn() -> bool) -> Result<Arc<dyn UsbDevice>, String> {
    if let Some(blocked) = &local.blocked { return Err(blocked.message()); }
    #[cfg(not(target_os = "macos"))]
    let _ = wanted;
    #[cfg(target_os = "linux")]
    if local.kernel {
        let system = crate::usb_linux::System::real();
        let needs_password = unattended_requires_password(by_hand, || system.allows_unattended());
        if needs_password {
            eprintln!("nightjar: USB {}: Linux's USB/IP server needs the password, which only an attach by hand asks for", local.busid);
        }
        return kernel_by_hand(needs_password, || {
            system.open_for(&local.busid, local.vid, local.pid, by_hand).map(|device| device as Arc<dyn UsbDevice>)
        });
    }
    let context = rusb::Context::new().map_err(|e| trf("USB devices could not be listed: {}", &[&e]))?;
    let devices = context.devices().map_err(|e| trf("USB devices could not be listed: {}", &[&e]))?;
    let device = plugged_in(&devices, &local.busid, local.vid, local.pid).ok_or_else(|| tr("The device was unplugged.").to_owned())?;
    #[cfg(windows)]
    {
        let isochronous = device.active_config_descriptor().is_ok_and(|c| has_isochronous(&c));
        if isochronous {
            let ports = device.port_numbers().unwrap_or_default();
            let nodes = crate::usb_winusb::nodes()?;
            let uses_winusb = crate::usb_winusb::uses_winusb(&nodes, local.vid, local.pid, &ports);
            if select_backend(Platform::Windows { uses_winusb }, true) == Backend::WinUsbIso {
                let paths = crate::usb_winusb::interface_paths(local.vid, local.pid, &ports)?;
                return winusb::open_device(&device, &local.busid, local.vid, local.pid, &paths);
            }
        }
    }
    // Linux: on record until its drivers have it back, for a Nightjar that never gets that far.
    #[cfg(target_os = "linux")]
    let kept = crate::usb_linux::note_taken(&local.busid).map(|taken| Box::new(taken) as libusb::Kept);
    #[cfg(not(target_os = "linux"))]
    let kept = None;
    let opened = libusb::open_device(&device, &local.busid, local.vid, local.pid, kept);
    #[cfg(target_os = "linux")]
    let (needs_password, kernel) = {
        let system = crate::usb_linux::System::real();
        let needs_password = matches!(opened, Err(rusb::Error::Access))
            && unattended_requires_password(by_hand, || system.allows_unattended());
        let kernel = move || {
            if let Some(missing) = system.missing() {
                eprintln!("nightjar: USB {}: libusb may not open it and Linux's USB/IP server can't take over: {missing:?}", local.busid);
                return None;
            }
            eprintln!("nightjar: USB {}: libusb may not open it; handing it to Linux's USB/IP server", local.busid);
            Some(system.open_for(&local.busid, local.vid, local.pid, by_hand).map(|device| device as Arc<dyn UsbDevice>))
        };
        (needs_password, kernel)
    };
    // macOS: a device one of its drivers keeps goes to a helper that runs as root. An
    // administrator's password installs it and allows it the device, once; the automatic
    // attach brings that prompt up too, and never again by itself after an attach that failed
    // behind it ([`auto`]).
    #[cfg(target_os = "macos")]
    let (needs_password, kernel) = (false, || Some(crate::usb_macos_root::open(&device, local, by_hand, wanted)));
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let (needs_password, kernel) = {
        let _ = by_hand;
        (false, || None)
    };
    // Linux's fallback asks for a password unless polkit authorizes the helper without
    // interaction, so an automatic attach there never brings up a prompt.
    open_or_kernel(opened, needs_password, kernel)
}

/// Records that automatic forwarding through usbipd-win cannot run because the device is not
/// shared yet (sharing requires Windows' administrator prompt) and returns the explanation.
pub(crate) fn usbipd_unattended_refusal() -> String {
    auto::note_password_failed();
    tr("Windows asks for administrator rights first. Choose “Use on PC”.").to_owned()
}

/// Opens `local` through usbipd-win: Windows keeps its own driver on it, and usbipd-win lends it
/// while it is attached ([`crate::usb_windows`]). When `by_hand` is false (automatic attach),
/// only a device already shared in usbipd-win is opened; never asks Windows for administrator
/// rights unattended.
#[cfg(windows)]
fn open_usbipd(local: &Local, by_hand: bool) -> Result<Arc<dyn UsbDevice>, String> {
    let cli = crate::usb_windows::Cli::find().ok_or_else(|| tr("Install the free program usbipd-win on this computer. Windows keeps its own driver for the device then.").to_owned())?;
    let journal = crate::usb_windows::Journal::real()?;
    let nodes = crate::usb_winusb::nodes()?;
    let instance_id = match crate::usb_winusb::instance_ids(&nodes, local.vid, local.pid, &ports_of(&local.busid)).as_slice() {
        [] => return Err(tr("The device was unplugged.").to_owned()),
        [id] => id.clone(),
        _ => return Err(tr("Two identical devices are on the same port number of different USB controllers, so Nightjar can’t tell them apart for usbipd-win. Plug one into another port.").to_owned()),
    };
    let picked = crate::usb_windows::Picked { busid: local.busid.clone(), vid: local.vid, pid: local.pid, instance_id, class: device_class(local) };
    crate::usb_windows::open_with_for(Arc::new(cli), journal, crate::usb_windows::LOOPBACK, &picked, by_hand).map(|device| device as Arc<dyn UsbDevice>)
}

#[cfg(not(windows))]
fn open_usbipd(_: &Local, _: bool) -> Result<Arc<dyn UsbDevice>, String> {
    Err(trf("The device could not be opened: {}", &[&"usbipd-win"]))
}

/// USB interface class triple (`bInterfaceClass`, `bInterfaceSubClass`, `bInterfaceProtocol`).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UsbInterfaceClass {
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

/// Device-level and interface-level USB class descriptors used to decide whether Windows USB
/// forwarding must temporarily tear down SDL's gamepad subsystem (`claim_opening`).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UsbClassInfo {
    pub device_class: u8,
    pub interfaces: Vec<UsbInterfaceClass>,
}

#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_AUDIO: u8 = 0x01;
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_HID: u8 = 0x03;
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_PRINTER: u8 = 0x07;
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_MASS_STORAGE: u8 = 0x08;
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_SMART_CARD: u8 = 0x0B;
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_VIDEO: u8 = 0x0E;
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_VENDOR_SPECIFIC: u8 = 0xFF;

/// Whether opening `vid:pid` on Windows should trigger full SDL gamepad subsystem teardown
/// (`claim_opening`) to release HIDAPI/DirectInput handles.
///
/// Flash drives, USB DACs, microphones, webcams, printers, and generic non-HID devices return
/// `false` so bystander controllers stay connected uninterrupted.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn needs_gamepad_suspend(
    vid: u16,
    pid: u16,
    info: &UsbClassInfo,
    attached_controller: bool,
) -> bool {
    if attached_controller || nightjar_policy::sc26_hid::is_sc26(vid, pid) {
        return true;
    }
    if info.interfaces.iter().any(|iface| {
        iface.class == CLASS_VENDOR_SPECIFIC && matches!(iface.subclass, 0x5D | 0x47)
    }) {
        // Xbox 360 XInput (FF/5D) and Xbox One/Series GIP (FF/47).
        return true;
    }
    if info.device_class == CLASS_HID {
        return true;
    }
    if info.interfaces.is_empty() {
        return info.device_class == 0 && is_known_controller_vendor(vid);
    }
    let has_non_boot_hid = info.interfaces.iter().any(|iface| {
        iface.class == CLASS_HID && !(iface.subclass == 0x01 && matches!(iface.protocol, 0x01 | 0x02))
    });
    if !has_non_boot_hid {
        return false;
    }
    // Composite media/storage devices (USB DACs, microphones, headsets, webcams) often expose an
    // auxiliary HID interface for volume/mute buttons; only suspend SDL gamepads for them when
    // they belong to a known controller vendor (e.g. DualSense / DualShock 4 audio + HID).
    let has_media_or_storage = info.interfaces.iter().any(|iface| {
        matches!(
            iface.class,
            CLASS_AUDIO | CLASS_VIDEO | CLASS_MASS_STORAGE | CLASS_PRINTER | CLASS_SMART_CARD
        )
    });
    if has_media_or_storage {
        return is_known_controller_vendor(vid);
    }
    true
}

/// Reads device- and interface-level USB classes of `local` without opening it.
#[cfg(windows)]
fn device_class_info(local: &Local) -> UsbClassInfo {
    let Ok(context) = rusb::Context::new() else { return UsbClassInfo::default() };
    let Ok(devices) = context.devices() else { return UsbClassInfo::default() };
    let Some(device) = devices.iter().find(|d| {
        busid(d.bus_number(), &d.port_numbers().unwrap_or_default()) == local.busid
            && d.device_descriptor()
                .is_ok_and(|desc| (desc.vendor_id(), desc.product_id()) == (local.vid, local.pid))
    }) else {
        return UsbClassInfo::default();
    };
    let device_class = device.device_descriptor().map_or(0, |d| d.class_code());
    let interfaces = device
        .active_config_descriptor()
        .map(|config| {
            config
                .interfaces()
                .flat_map(|iface| {
                    iface.descriptors().map(|desc| UsbInterfaceClass {
                        class: desc.class_code(),
                        subclass: desc.sub_class_code(),
                        protocol: desc.protocol_code(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    UsbClassInfo { device_class, interfaces }
}

/// bDeviceClass of `local`, or its first interface's class when that is 0, read from the
/// descriptors libusb lists without opening it; 0 when it can't tell.
#[cfg(windows)]
fn device_class(local: &Local) -> u8 {
    let info = device_class_info(local);
    if info.device_class != 0 {
        info.device_class
    } else {
        info.interfaces.first().map_or(0, |iface| iface.class)
    }
}

/// Ownership of a `usbipd-win` bind created via UAC before suspending SDL gamepads.
#[cfg(windows)]
struct PreShared {
    cli: Arc<crate::usb_windows::Cli>,
    journal: crate::usb_windows::Journal,
    instance_id: String,
    guid: String,
}

#[cfg(windows)]
impl PreShared {
    fn undo_now(self) {
        if let Err(e) = crate::usb_windows::unshare(&*self.cli, &self.journal, &self.instance_id, &self.guid) {
            eprintln!("nightjar: USB: unsharing {} after failed open failed: {e}; the next start retries", self.instance_id);
        }
    }
}

/// Wraps a `usbipd-win` `UsbDevice` whose UAC `usbipd bind` ran ahead of SDL gamepad suspend, so
/// detaching/closing still unbinds the share Nightjar created.
#[cfg(windows)]
struct PreSharedUsbDevice {
    inner: Arc<dyn UsbDevice>,
    shared: Mutex<Option<PreShared>>,
}

#[cfg(windows)]
impl PreSharedUsbDevice {
    fn release_share(&self) {
        let Some(shared) = self.shared.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        if let Err(e) = std::thread::Builder::new().name("usbipd-unbind".into()).spawn(move || {
            if let Err(why) = crate::usb_windows::unshare(&*shared.cli, &shared.journal, &shared.instance_id, &shared.guid) {
                eprintln!("nightjar: USB: {} stays shared through usbipd-win until the next start: {why}", shared.instance_id);
            }
        }) {
            eprintln!("nightjar: USB: no thread to unshare the device ({e}); the next start does");
        }
    }
}

#[cfg(windows)]
impl UsbDevice for PreSharedUsbDevice {
    fn describe(&self) -> nightjar_core::usb::wire::Device { self.inner.describe() }
    fn class(&self) -> u8 { self.inner.class() }
    fn submit(&self, transfer: nightjar_core::usb::Transfer, done: nightjar_core::usb::Completion) { self.inner.submit(transfer, done); }
    fn unlink(&self, seqnum: u32) { self.inner.unlink(seqnum); }
    fn close(&self) {
        self.inner.close();
        self.release_share();
    }
    /// The share stays, or Windows would ask the administrator to end it now and to make it
    /// again once the PC takes the device.
    fn give_back(&self) -> bool {
        self.inner.give_back()
    }
    fn relay(&self) -> Option<std::io::Result<Arc<dyn nightjar_core::usb::Tunnel>>> { self.inner.relay() }
}

#[cfg(windows)]
impl Drop for PreSharedUsbDevice {
    fn drop(&mut self) {
        self.release_share();
    }
}

/// Runs `usbipd-win` pre-checks and any required UAC `usbipd bind` *before* suspending SDL
/// gamepads, so waiting on or cancelling the UAC prompt never tears down controllers.
#[cfg(windows)]
fn pre_share_usbipd(local: &Local, by_hand: bool) -> Result<Option<PreShared>, String> {
    use crate::usb_windows::Usbipd;
    let cli = Arc::new(
        crate::usb_windows::Cli::find()
            .ok_or_else(|| tr("Install the free program usbipd-win on this computer. Windows keeps its own driver for the device then.").to_owned())?,
    );
    let journal = crate::usb_windows::Journal::real()?;
    let nodes = crate::usb_winusb::nodes()?;
    let instance_id = match crate::usb_winusb::instance_ids(&nodes, local.vid, local.pid, &ports_of(&local.busid)).as_slice() {
        [] => return Err(tr("The device was unplugged.").to_owned()),
        [id] => id.clone(),
        _ => return Err(tr("Two identical devices are on the same port number of different USB controllers, so Nightjar can’t tell them apart for usbipd-win. Plug one into another port.").to_owned()),
    };
    let state = cli.state()?;
    let device = crate::usb_windows::find(&state, &instance_id)
        .ok_or_else(|| tr("usbipd-win doesn’t list this device. Unplug it and plug it in again.").to_owned())?;
    if device.busid().is_none() {
        return Err(tr("usbipd-win doesn’t list this device. Unplug it and plug it in again.").to_owned());
    }
    if !by_hand && !device.shared() && !device.attached() {
        return Err(usbipd_unattended_refusal());
    }
    // Verify usbipd-win's service answers on loopback before triggering UAC or suspending pads.
    std::net::TcpStream::connect_timeout(&crate::usb_windows::LOOPBACK, Duration::from_secs(3))
        .map_err(|_| tr("usbipd-win isn’t running: start its service, then retry.").to_owned())?;
    match crate::usb_windows::share_for(&*cli, &journal, device, by_hand)? {
        crate::usb_windows::Share::Ours { instance_id, guid } => Ok(Some(PreShared { cli, journal, instance_id, guid })),
        crate::usb_windows::Share::Theirs => Ok(None),
    }
}

/// How a device is opened for an attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// libusb, WinUSB or Linux's usbip-host, as [`open`] chooses.
    Direct,
    /// usbipd-win, which the user asked for ([`open_usbipd`]).
    Usbipd,
}

/// libusb's answer for a device, with Linux's own USB/IP server ([`usb_linux`](crate::usb_linux))
/// taking over when libusb was refused permission (`EACCES`, no udev rule gives the user the
/// device): `kernel` opens it there, or is None when that can't run on this computer. The udev
/// advice stays when there is no such fallback, and follows the fallback's own failure. That
/// server asks for the password (polkit's `auth_admin`, every time), so an `unattended` attach
/// (the automatic one) never starts it: it keeps the udev advice and counts as a password that
/// did not go through, which leaves the device to an attach by hand ([`auto`]). On macOS the
/// other route is a helper that runs as root ([`usb_macos_root`](crate::usb_macos_root)), for
/// the automatic attach too (never `unattended`: it needs the password once for a device, and
/// asks for it by itself), and macOS's refusal takes the udev advice's place.
fn open_or_kernel<T>(opened: Result<T, rusb::Error>, unattended: bool, kernel: impl FnOnce() -> Option<Result<T, String>>) -> Result<T, String> {
    match opened {
        Err(rusb::Error::Access) if unattended => {
            auto::note_password_failed();
            Err(open_error(rusb::Error::Access))
        }
        Err(rusb::Error::Access) => match kernel() {
            Some(Ok(device)) => Ok(device),
            Some(Err(why)) => Err(format!("{why} {}", open_error(rusb::Error::Access))),
            None => Err(open_error(rusb::Error::Access)),
        },
        other => other.map_err(open_error),
    }
}

/// Returns whether Linux's kernel helper requires a password prompt for this open: true when
/// started automatically (`!by_hand`) and polkit will not authorize the helper non-interactively
/// (`!allows_unattended()`).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn unattended_requires_password(by_hand: bool, allows_unattended: impl FnOnce() -> bool) -> bool {
    !by_hand && !allows_unattended()
}

/// Linux's USB/IP server for a device that goes there first (`Local::kernel`: a webcam or an
/// audio device). It asks for the password (polkit's `auth_admin`), so an `unattended` attach
/// (the automatic one when polkit would prompt) never starts `kernel`: it says to press Attach
/// and counts as a password that did not go through, leaving the device to an attach by hand
/// ([`auto`]). When a local polkit rule authorizes the helper without a prompt, `unattended` is
/// false and the helper runs.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn kernel_by_hand<T>(unattended: bool, kernel: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if unattended {
        auto::note_password_failed();
        return Err(tr("Linux asks for your password first. Choose “Use on PC”.").to_owned());
    }
    kernel()
}

fn open_error(e: rusb::Error) -> String {
    match e {
        rusb::Error::Access if cfg!(windows) => tr("Windows refused to open the device; another program may be using it.").to_owned(),
        // libusb takes a device from a macOS driver only as root or with Apple's
        // com.apple.vm.device-access entitlement, which Nightjar's build doesn't carry.
        rusb::Error::Access if cfg!(target_os = "macos") => tr("macOS refused to open the device: its own driver or another program is using it.").to_owned(),
        rusb::Error::Access => tr("No permission to open the device. Add a udev rule that gives your user access to it.").to_owned(),
        rusb::Error::Busy => tr("Another driver or program holds the device.").to_owned(),
        rusb::Error::NoDevice | rusb::Error::NotFound => tr("The device was unplugged.").to_owned(),
        rusb::Error::NotSupported if cfg!(windows) => Blocked::NoWinUsb(tr("another driver").to_owned()).message(),
        e => trf("The device could not be opened: {}", &[&e]),
    }
}

/// The USB devices plugged in here during a stream, and what the PC made of each one that went there.
pub struct Panel {
    forwarder: Arc<Forwarder>,
    /// What the app found plugged in here ([`plugged::Watch`]).
    local: Option<Vec<Local>>,
    /// The last thing that failed, until the next action.
    pub error: Option<String>,
    /// Devices being opened on their own thread, and what failed there.
    opening: Arc<Mutex<Opening>>,
    /// The devices (by [`auto_key`]) attached whenever they are plugged in during a stream.
    auto: Arc<Mutex<Vec<String>>>,
    /// Whether this stream may use the saved Automatic list.
    pub auto_enabled: bool,
    /// Set when the user changed `auto`, until the settings are saved.
    auto_changed: bool,
    /// The devices (by [`auto_key`]) that come along with this stream only.
    once: Arc<Mutex<Vec<String>>>,
    /// The system may ask for a password or administrator rights: no stream runs yet ([`ahead`]).
    prompts: Arc<AtomicBool>,
    /// "Use on PC" was said about these; it counts once the device could be opened.
    said_yes: Vec<(Local, Kind)>,
    /// The devices (by [`auto_key`]) hidden from forwarding and never offered or auto-attached.
    ignored: Arc<Mutex<Vec<String>>>,
    /// Set when the user changed `ignored`, until the settings are saved.
    ignored_changed: bool,
    /// Dropped with the panel, which ends the thread that attaches `auto`'s devices.
    auto_thread: Option<auto::AutoHandle>,
    /// The devices (by [`auto_key`]) whose password prompt was cancelled: the automatic attach
    /// leaves them alone until the user attaches one by hand or ticks Automatic again.
    quiet: Arc<Mutex<Vec<String>>>,
    /// What this stream's forwarded devices are claimed as ([`crate::usb_arbitration`]), so
    /// the panel's end gives every controller among them back.
    owner: u64,
    /// The shares Nightjar left in usbipd-win when it stopped, as last counted.
    usbipd_left: Arc<AtomicUsize>,
    /// macOS's root helper is being removed, behind its password prompt.
    removing_helper: Arc<AtomicBool>,
}

#[derive(Default)]
struct Opening {
    busids: Vec<String>,
    /// What the automatic attach opens after them, one at a time. None until it has looked at the ports once.
    due: Option<Vec<String>>,
    /// Why the last attach of the device at a port failed before the PC was asked, until the next one.
    failed: std::collections::HashMap<String, String>,
    /// What failed about no device in particular.
    error: Option<String>,
}

impl Opening {
    /// Marks `busid` as currently opening; returns `false` if already in flight.
    fn try_start(&mut self, busid: &str) -> bool {
        if self.busids.iter().any(|b| b == busid) {
            return false;
        }
        self.busids.push(busid.to_owned());
        self.failed.remove(busid);
        true
    }

    /// Whether `busid` is being opened, or will be by itself: also before anybody has looked.
    fn is_coming(&self, busid: &str) -> bool {
        self.busids.iter().any(|b| b == busid) || self.due.as_ref().is_none_or(|due| due.iter().any(|b| b == busid))
    }

    /// The turn of `busid` among those that are due.
    fn is_next(&mut self, busid: &str) {
        self.due.iter_mut().for_each(|due| due.retain(|b| b != busid));
    }

    fn finish(&mut self, busid: &str) {
        self.busids.retain(|b| b != busid);
    }
}

/// Ensures `busid` is removed from `Opening::busids` even if `open`/`attach` panics.
struct OpeningGuard<'a> {
    opening: &'a Mutex<Opening>,
    busid: String,
}

impl Drop for OpeningGuard<'_> {
    fn drop(&mut self) {
        self.opening.lock().unwrap_or_else(PoisonError::into_inner).finish(&self.busid);
    }
}

/// Opens and attaches `local`, which the caller marked as being opened (`by_hand`: the user
/// started it, not the automatic attach); returns whether attach succeeded, and records any
/// failure on the panel. A failure behind the password puts `local` on `quiet`
/// ([`auto::hushed_on_password_failure`]).
fn attach_tracked(forwarder: &Forwarder, owner: u64, (route, by_hand): (Route, bool), opening: &Mutex<Opening>, quiet: &Mutex<Vec<String>>, local: &Local) -> bool {
    let _guard = OpeningGuard { opening, busid: local.busid.clone() };
    match auto::hushed_on_password_failure(quiet, local, || attach_now(forwarder, owner, route, by_hand, local)) {
        Ok(_) => true,
        Err(e) => {
            opening.lock().unwrap_or_else(PoisonError::into_inner).failed.insert(local.busid.clone(), e);
            false
        }
    }
}

impl Panel {
    /// `auto`: the devices to attach whenever they are plugged in (the `usb_auto` setting).
    /// `ignored`: the devices hidden from forwarding (the `usb_ignored` setting).
    pub fn new(forwarder: Forwarder, auto_enabled: bool, auto: Vec<String>, ignored: Vec<String>) -> Self {
        Self::bringing(forwarder, auto_enabled, (auto, ignored), Vec::new(), false)
    }

    /// `once`: the devices that come along with this stream only. `prompts`: whether the system may ask for them.
    fn bringing(forwarder: Forwarder, auto_enabled: bool, (mut auto, ignored): (Vec<String>, Vec<String>), once: Vec<String>, prompts: bool) -> Self {
        auto.retain(|k| !ignored.contains(k));
        let mut panel = Self {
            forwarder: Arc::new(forwarder), local: None, error: None, opening: Arc::default(),
            auto_enabled, auto: Arc::new(Mutex::new(auto)), auto_changed: false, once: Arc::new(Mutex::new(once)),
            prompts: Arc::new(AtomicBool::new(prompts)), said_yes: Vec::new(),
            ignored: Arc::new(Mutex::new(ignored)), ignored_changed: false,
            auto_thread: None, quiet: Arc::default(),
            owner: crate::usb_arbitration::Registry::global().owner(), usbipd_left: Arc::default(),
            removing_helper: Arc::default(),
        };
        panel.start_auto();
        panel
    }

    /// The devices that come along with this stream only, as the player chose before it.
    pub fn bring_once(&mut self, once: Vec<String>) {
        *self.once() = once;
        self.start_auto();
    }

    fn once(&self) -> MutexGuard<'_, Vec<String>> {
        self.once.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn opening(&self) -> MutexGuard<'_, Opening> {
        self.opening.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts what usbipd-win still lends since Nightjar stopped, on a thread of its own: it asks that service.
    #[cfg(windows)]
    fn count_leftovers(&self) {
        let left = self.usbipd_left.clone();
        let count = move || left.store(crate::usb_windows::leftovers(), Ordering::Relaxed);
        if let Err(e) = std::thread::Builder::new().name("usbipd-left".into()).spawn(count) {
            eprintln!("nightjar: USB: usbipd-win's shares could not be counted: {e}");
        }
    }

    pub fn attachments(&self) -> Vec<Attachment> {
        self.forwarder.list()
    }

    /// The attachment of `local` that is still going, if any.
    pub fn active(&self, local: &Local) -> Option<Attachment> {
        self.attachments().into_iter().find(|a| a.is_active() && a.busid == local.busid)
    }

    pub fn take_opening_error(&mut self) -> Option<String> {
        self.opening().error.take()
    }

    /// Where the device at `busid` stands, with what it waits for or what went wrong in one line.
    pub fn stand(&self, busid: &str) -> (Stand, Option<String>) {
        let attachments = self.attachments();
        let mine = || attachments.iter().rev().filter(|a| a.busid == busid);
        if let Some(active) = mine().find(|a| a.is_active()) {
            return match active.phase {
                Phase::Attached => (Stand::OnPc, None),
                Phase::Waiting { .. } => (Stand::Waiting, Some(phase_label(&active.phase))),
                _ => (Stand::OnItsWay, None),
            };
        }
        let opening = self.opening();
        if opening.busids.iter().any(|b| b == busid) {
            return (Stand::OnItsWay, None);
        }
        let failed = opening.failed.get(busid).cloned().or_else(|| {
            mine().next().filter(|last| phase_failed(&last.phase)).map(|last| phase_label(&last.phase))
        });
        (if failed.is_some() { Stand::Failed } else { Stand::Here }, failed)
    }

    /// What was said about the model `key`, for the lists.
    pub fn answers(&self, key: &str) -> Answers {
        let mut answers = usb_devices::answers(key, &self.auto(), &self.once(), &self.ignored());
        answers.along &= self.auto_enabled;
        answers
    }

    /// The devices the app found plugged in here.
    pub fn found(&mut self, local: Vec<Local>) {
        for device in local.iter().filter(|device| device.usbipd.is_shared()) {
            self.unhush(device);
        }
        #[cfg(windows)]
        self.count_leftovers();
        let mut opening = self.opening();
        opening.failed.retain(|busid, _| local.iter().any(|l| l.busid == *busid));
        drop(opening);
        self.local = Some(local);
    }

    /// "Use on PC" for the device at `busid`: it goes to the PC now, and `kind` says whether its model
    /// comes along by itself from then on, unless the system's question about it gets a no.
    pub fn use_on_pc(&mut self, busid: &str, kind: Kind) {
        let Some(device) = self.displayed(busid) else { return };
        self.no_longer_kept(&auto_key(device.vid, device.pid));
        let route = auto::auto_route(&device).unwrap_or(Route::Direct);
        self.unhush(&device);
        self.start_attach(&device, route);
        self.said_yes.push((device, kind));
    }

    /// Remembers the yes about each device that has been opened since. One that could not be is forgotten.
    fn remember_opened(&mut self) {
        for (device, kind) in std::mem::take(&mut self.said_yes) {
            let opening = self.opening().busids.contains(&device.busid);
            if opening {
                self.said_yes.push((device, kind));
            } else if self.active(&device).is_some() {
                self.answer(&device, kind, true);
            }
        }
    }

    /// Takes "Keep here" back for the model `key`.
    fn no_longer_kept(&mut self, key: &str) {
        let kept = {
            let mut ignored = self.ignored();
            let before = ignored.len();
            ignored.retain(|k| k != key);
            ignored.len() != before
        };
        self.ignored_changed |= kept;
    }

    /// "Keep here" for the device at `busid`.
    pub fn keep_here(&mut self, busid: &str, kind: Kind) {
        let Some(device) = self.displayed(busid) else { return };
        self.answer(&device, kind, false);
        if let Some(active) = self.active(&device) {
            self.detach(active.request_id);
        }
    }

    /// "Bring it along by itself" for the device at `busid`: on, it goes to the PC now as well.
    pub fn bring_along(&mut self, busid: &str, kind: Kind, on: bool) {
        let Some(device) = self.displayed(busid) else { return };
        if on { self.set_auto(&device) } else { self.answer(&device, kind, false) }
    }

    /// Gives the device at `busid` back to this computer.
    pub fn give_back(&mut self, busid: &str) {
        if let Some(device) = self.displayed(busid) {
            self.once().retain(|k| *k != auto_key(device.vid, device.pid));
        }
        let active = self.attachments().into_iter().find(|a| a.is_active() && a.busid == busid);
        if let Some(active) = active {
            self.detach(active.request_id);
        }
    }

    /// Remembers what was said about a model. A game that keeps the marked devices here leaves the
    /// answers of the others alone: there it counts for this stream.
    fn answer(&mut self, device: &Local, kind: Kind, yes: bool) {
        let key = auto_key(device.vid, device.pid);
        let (along, keep) = {
            let (mut along, mut once, mut keep) = (self.auto(), self.once(), self.ignored());
            let before = (along.clone(), keep.clone());
            once.retain(|k| *k != key);
            if self.auto_enabled {
                usb_devices::answer(kind, &key, yes, true, &mut along, &mut Vec::new(), &mut keep);
            } else if yes {
                keep.retain(|k| *k != key);
            }
            (before.0 != *along, before.1 != *keep)
        };
        self.auto_changed |= along;
        self.ignored_changed |= keep;
        if yes && along { self.start_auto(); }
    }

    /// What the stream should say now about a device being attached, by hand or
    /// automatically, or about its helper being removed: why macOS is asking for the password,
    /// which its prompt may not say ([`usb_macos_root`](crate::usb_macos_root)).
    pub fn take_notice(&mut self) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            crate::usb_macos_root::asking()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    /// Whether macOS's root helper is installed, which takes the devices an administrator
    /// allowed it without asking again, and whether it is being removed.
    pub fn helper_installed(&self) -> (bool, bool) {
        #[cfg(target_os = "macos")]
        let installed = crate::usb_macos_root::installed();
        #[cfg(not(target_os = "macos"))]
        let installed = false;
        (installed, self.removing_helper.load(Ordering::Acquire))
    }

    /// Removes macOS's root helper and what it was allowed, as the user asked: macOS asks for
    /// an administrator's password. What fails shows like a failed attach.
    pub fn remove_helper(&mut self) {
        self.error = None;
        #[cfg(target_os = "macos")]
        {
            if self.removing_helper.swap(true, Ordering::AcqRel) { return; }
            let (forwarder, opening, removing) = (self.forwarder.clone(), self.opening.clone(), self.removing_helper.clone());
            let spawned = std::thread::Builder::new().name("usb-helper-remove".into()).spawn(move || {
                if let Err(e) = crate::usb_macos_root::remove(&|| !forwarder.is_ended()) {
                    opening.lock().unwrap_or_else(PoisonError::into_inner).error = Some(e);
                }
                removing.store(false, Ordering::Release);
            });
            if let Err(e) = spawned {
                self.removing_helper.store(false, Ordering::Release);
                self.error = Some(trf("The USB helper could not be started: {}", &[&e]));
            }
        }
    }

    // Resolve clicks against the list the user saw. A refresh that finished while
    // drawing may already have a different model at this port.
    fn displayed(&self, busid: &str) -> Option<Local> {
        self.local.as_ref()?.iter().find(|d| d.busid == busid).cloned()
    }

    /// The shares Nightjar left in usbipd-win when it stopped (as the last list found them), and
    /// whether they are being given back. Picks up how the last giving back went: a failure is
    /// the panel's error, and the list is read again.
    pub fn usbipd_left(&mut self) -> (usize, bool) {
        #[cfg(windows)]
        if let Some(given) = crate::usb_windows::take_given_back() {
            if let Err(e) = given { self.error = Some(e); }
            self.count_leftovers();
        }
        #[cfg(windows)]
        let giving = crate::usb_windows::giving_back();
        #[cfg(not(windows))]
        let giving = false;
        (self.usbipd_left.load(Ordering::Relaxed), giving)
    }

    /// Gives back what Nightjar left shared in usbipd-win, as the user asked (Windows asks for
    /// administrator rights).
    pub fn give_back_usbipd(&mut self) {
        self.error = None;
        #[cfg(windows)]
        crate::usb_windows::give_back_in_background();
    }

    fn start_attach(&mut self, local: &Local, route: Route) {
        self.error = None;
        if !self.opening().try_start(&local.busid) { return; }
        // Opening devices (SetupAPI/libusb string reads, WinUSB handles, usbip-host bind) runs off the drawing thread.
        let busid = local.busid.clone();
        let (forwarder, opening, quiet, ignored, local, owner) = (
            self.forwarder.clone(),
            self.opening.clone(),
            self.quiet.clone(),
            self.ignored.clone(),
            local.clone(),
            self.owner,
        );
        let spawned = std::thread::Builder::new().name("usb-open".into()).spawn(move || {
            let key = auto_key(local.vid, local.pid);
            if attach_tracked(&forwarder, owner, (route, true), &opening, &quiet, &local)
                && ignored.lock().unwrap_or_else(PoisonError::into_inner).contains(&key)
            {
                for active in forwarder
                    .list()
                    .into_iter()
                    .filter(|a| a.is_active() && auto_key(a.vid, a.pid) == key)
                {
                    let _ = forwarder.detach(active.request_id);
                }
            }
        });
        if let Err(e) = spawned {
            self.opening().finish(&busid);
            self.error = Some(trf("The device could not be opened: {}", &[&e]));
        }
    }

    pub fn detach(&mut self, request_id: u32) {
        self.error = None;
        if !self.forwarder.detach(request_id) { self.error = Some(tr("The device was no longer attached.").to_owned()); }
    }

    /// Handles a USB message from the PC. Returns the device the PC takes now after it waited
    /// for its sign-in: it works in the stream again until [`Panel::open_again`], so what is
    /// held on it goes up first.
    #[must_use]
    pub fn on_message(&self, message: nightjar_core::usb::UsbMessage) -> Option<Attachment> {
        let request_id = message.request_id();
        let ready = || {
            self.attachments()
                .into_iter()
                .find(|a| a.request_id == request_id && a.phase == Phase::Ready)
        };
        let before = ready();
        self.forwarder.on_message(message);
        // Once: a PC that says it again must not have the device opened twice.
        if before.is_some() { None } else { ready() }
    }

    /// Opens the device of `waited` for the PC again, on a thread. One that can't be opened
    /// ends with what the user can do about it: nothing asks for a password here, minutes after
    /// the click.
    pub fn open_again(&self, waited: Attachment) {
        let (forwarder, opening, owner) =
            (self.forwarder.clone(), self.opening.clone(), self.owner);
        let request_id = waited.request_id;
        let failed = {
            let (forwarder, opening) = (forwarder.clone(), opening.clone());
            let busid = waited.busid.clone();
            move |why: String| {
                if forwarder.detach(request_id) {
                    opening
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .failed
                        .insert(busid.clone(), why);
                }
            }
        };
        let on_thread = failed.clone();
        let spawned = std::thread::Builder::new()
            .name("usb-open".into())
            .spawn(move || {
                let wanted = || {
                    forwarder
                        .list()
                        .iter()
                        .any(|a| a.request_id == request_id && a.phase == Phase::Ready)
                };
                let open = || {
                    let here = list()?.into_iter().find(|l| {
                        (l.vid, l.pid) == (waited.vid, waited.pid) && l.busid == waited.busid
                    });
                    let local = here.ok_or_else(|| tr("The device was unplugged.").to_owned())?;
                    open_for_pc(
                        &forwarder,
                        owner,
                        auto::auto_route(&local).unwrap_or(Route::Direct),
                        false,
                        &local,
                    )
                };
                match tried_again(REOPEN_PAUSE, wanted, open) {
                    Some(Ok(device)) => {
                        forwarder.resume(request_id, device);
                    }
                    Some(Err(why)) => on_thread(why),
                    None => {}
                }
            });
        if let Err(e) = spawned {
            failed(trf("The device could not be opened: {}", &[&e]));
        }
    }
}

/// How long a device given back a moment ago has to come up here again between two tries to
/// open it: macOS and usbipd-win plug it in anew.
const REOPEN_PAUSE: Duration = Duration::from_secs(1);

/// Runs `open` up to three times, `pause` apart, while it is `wanted`; None when it no longer is.
fn tried_again<T>(
    pause: Duration,
    wanted: impl Fn() -> bool,
    open: impl Fn() -> Result<T, String>,
) -> Option<Result<T, String>> {
    for _ in 0..2 {
        if !wanted() {
            return None;
        }
        if let Ok(opened) = open() {
            return Some(Ok(opened));
        }
        std::thread::sleep(pause);
    }
    wanted().then(open)
}

/// What the PC says about USB devices from here: whether it takes them now and, from a PC that
/// tells, what is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub availability: Availability,
    pub state: Option<UsbHostState>,
}

impl Offer {
    /// Not asked, or nothing to ask.
    pub const NONE: Self = Self { availability: Availability::Unsupported(None), state: None };
}

/// `native` is the PC's native capabilities, None when there was nothing to ask (a host without
/// the native API).
pub fn offer(caps: &HostCapabilities, native: Option<Result<NativeCapabilities, String>>) -> Offer {
    match native {
        None => Offer::NONE,
        Some(Ok(native)) => {
            let caps = caps.with_native(&native);
            Offer { availability: caps.availability(Feature::UsbForwarding), state: caps.usb_state() }
        }
        Some(Err(e)) => {
            eprintln!("nightjar: USB: the PC's capabilities could not be read: {e}");
            Offer { availability: Availability::Unknown, state: None }
        }
    }
}

/// Why the stream controls offer no USB devices, or None when the PC takes them or never does:
/// a PC without the feature is no news to somebody who did not ask for it.
pub fn refusal(offer: Offer) -> Option<&'static str> {
    match (offer.availability, offer.state) {
        (Availability::Unsupported(Some(Reason::UsbPermission)), _) => Some(en(
            "This PC has not allowed USB devices for this device. On the PC, open the web UI’s Devices page and allow USB devices for it.",
        )),
        (Availability::Unsupported(Some(Reason::UsbSetup)), Some(state)) => Some(match state {
            UsbHostState::SettingUp => en("The PC is being set up for USB devices."),
            UsbHostState::NeedsRestart => en("Restart the PC once to use USB devices on it."),
            UsbHostState::NeedsAdministrator => en("The PC’s administrator has to install its USB driver first. The PC’s web UI shows how, under Devices."),
            UsbHostState::Off => en("USB devices are turned off on this PC. Turn them on in its web UI, under Devices."),
            _ => en("This PC needs one step for USB devices. After the stream, choose “USB devices” in the PC’s menu in Nightjar, or press Set up in its web UI under Devices."),
        }),
        (Availability::Unknown, _) => Some(en("Could not ask the PC whether it forwards USB devices.")),
        _ => None,
    }
}

impl Drop for Panel {
    /// The stream is over: a device still being opened finds the forwarder ended, and every
    /// controller forwarded during it is read here again.
    fn drop(&mut self) {
        self.forwarder.end();
        crate::usb_arbitration::Registry::global().release_owner(self.owner);
    }
}

/// How long opening a device waits for the gamepads to let go of it, should it be one.
const ARBITRATION_WAIT: Duration = Duration::from_millis(1000);

/// Opens `local` and asks the PC to attach it; what failed, for the user.
fn attach_now(forwarder: &Forwarder, owner: u64, route: Route, by_hand: bool, local: &Local) -> Result<u32, String> {
    let request_id = open_for_pc(forwarder, owner, route, by_hand, local)
        .and_then(|device| {
            forwarder
                .attach(device, sent_name(&local.name))
                .map_err(|e| attach_error(&e))
        })
        .inspect_err(|e| {
            eprintln!(
                "nightjar: USB {}: attaching {} failed: {e}",
                local.busid, local.name
            )
        })?;
    eprintln!(
        "nightjar: USB {}: asked the PC to attach {} ({:04x}:{:04x}), request {request_id}",
        local.busid, local.name, local.vid, local.pid
    );
    Ok(request_id)
}

/// Opens `local`; what failed, for the user. A controller is paused here from now until the
/// device is closed or given back ([`crate::usb_arbitration`]).
fn open_for_pc(
    forwarder: &Forwarder,
    owner: u64,
    route: Route,
    by_hand: bool,
    local: &Local,
) -> Result<Arc<dyn UsbDevice>, String> {
    if forwarder.is_ended() {
        return Err(attach_error(&AttachError::Ended));
    }
    // An unshared usbipd-win device needs Windows' administrator prompt, so automatic attach
    // refuses it before claiming controller arbitration (avoiding a needless gamepad drop).
    if route == Route::Usbipd && !by_hand && !local.usbipd.is_shared() {
        return Err(usbipd_unattended_refusal());
    }
    use crate::usb_arbitration::{Arbitrated, Forwarded, Registry};
    #[cfg(windows)]
    let pre_shared = if route == Route::Usbipd && by_hand && !local.usbipd.is_shared() {
        pre_share_usbipd(local, by_hand)?
    } else {
        None
    };
    #[cfg(windows)]
    if forwarder.is_ended() {
        // The stream can close while the user is answering the UAC bind prompt.
        if let Some(shared) = pre_shared {
            shared.undo_now();
        }
        return Err(attach_error(&AttachError::Ended));
    }
    #[cfg(windows)]
    let suspend_pads = {
        let info = device_class_info(local);
        let attached_pad = crate::gamepad::Gamepads::is_attached_usb_id(local.vid, local.pid);
        needs_gamepad_suspend(local.vid, local.pid, &info, attached_pad)
    };
    #[cfg(not(windows))]
    let suspend_pads = false;
    let device = Forwarded::new(local.vid, local.pid, &local.busid);
    let claim = if suspend_pads {
        Registry::global().claim_opening(owner, device)
    } else {
        Registry::global().claim(owner, device)
    };
    if !claim.wait_applied(ARBITRATION_WAIT) {
        eprintln!("nightjar: USB {}: the controllers did not let go in time; opening it anyway", local.busid);
    }
    let opened = match route {
        Route::Direct => open(local, by_hand, &|| !forwarder.is_ended()),
        Route::Usbipd => open_usbipd(local, by_hand),
    };
    claim.finish_opening();
    #[cfg(windows)]
    let opened = match (opened, pre_shared) {
        (Ok(device), Some(shared)) => Ok(Arc::new(PreSharedUsbDevice { inner: device, shared: Mutex::new(Some(shared)) }) as Arc<dyn UsbDevice>),
        (Ok(device), None) => Ok(device),
        (Err(e), Some(shared)) => {
            shared.undo_now();
            Err(e)
        }
        (Err(e), None) => Err(e),
    };
    opened.map(|device| Arbitrated::wrap(device, claim))
}

fn attach_error(e: &AttachError) -> String {
    match e {
        AttachError::Ended => tr("The stream ended.").to_owned(),
        AttachError::Busy => tr("The device is attached already.").to_owned(),
        AttachError::Invalid => tr("The device’s name or bus ID can’t be sent to the PC.").to_owned(),
        AttachError::Send(SendError::Unsupported) => tr("The PC does not forward USB devices.").to_owned(),
        AttachError::Send(e) => trf("The request did not reach the PC: {}", &[&format!("{e:?}")]),
    }
}

/// Whether SDL reads the model as a controller now, which goes through the stream.
pub fn is_controller(vid: u16, pid: u16) -> bool {
    crate::gamepad::Gamepads::is_attached_usb_id(vid, pid)
}

/// What the user sees of an attachment's phase.
pub fn phase_label(phase: &Phase) -> String {
    match phase {
        Phase::Asking => tr("Asking the PC").to_owned(),
        Phase::Waiting { .. } => tr("Waits until somebody signs in at the PC").to_owned(),
        Phase::Ready | Phase::Opening => tr("Connecting").to_owned(),
        Phase::Attached => tr("Attached").to_owned(),
        Phase::Ended { error: Some(error), .. } => trf("Failed: {}", &[error]),
        Phase::Ended { state, reason, error: None } => match (state, reason) {
            (_, UsbReason::Permission) => tr("On the PC, open Devices and allow USB forwarding for this client.").to_owned(),
            (_, UsbReason::Disabled) => tr("USB devices are turned off on this PC. Turn them on in its web UI, under Devices.").to_owned(),
            (_, UsbReason::Limit) => tr("The PC has as many USB devices attached as it allows.").to_owned(),
            (_, UsbReason::Driver) => tr("On the PC, open Troubleshoot to install or repair the USB/IP driver.").to_owned(),
            (_, UsbReason::TunnelTimeout) => tr("The connection to the PC timed out.").to_owned(),
            (_, UsbReason::DeviceError) => tr("The device stopped answering.").to_owned(),
            (_, UsbReason::SessionEnd) => tr("Detached when the stream ended.").to_owned(),
            (_, UsbReason::Locked) => tr("The PC is locked. Sign in there, then attach the device again.").to_owned(),
            (_, UsbReason::NetworkAdapter) => tr("Network adapters stay here. The PC takes them only with “Allow USB network adapters” on in its Settings.").to_owned(),
            (_, UsbReason::TooMany) => tr("Too many tries. Wait a minute, then attach the device again.").to_owned(),
            (_, UsbReason::Restart) => tr("Restart the PC once to use USB devices on it.").to_owned(),
            (UsbState::Refused, _) => tr("The PC refused the device.").to_owned(),
            (UsbState::Failed, _) => tr("Attaching failed on the PC.").to_owned(),
            _ => tr("Detached").to_owned(),
        },
    }
}

/// Whether the phase is an ending the user should notice.
pub fn phase_failed(phase: &Phase) -> bool {
    matches!(phase, Phase::Ended { error: Some(_), .. } | Phase::Ended { state: UsbState::Refused | UsbState::Failed, .. })
        || matches!(phase, Phase::Ended { reason, .. } if !matches!(reason, UsbReason::None | UsbReason::SessionEnd))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod opening_tests {
    use super::*;

    #[test]
    fn opening_dedups_concurrent_opens_and_guard_releases_busid() {
        let opening = Mutex::new(Opening::default());
        assert!(opening.lock().unwrap().try_start("1-2"));
        assert!(!opening.lock().unwrap().try_start("1-2"), "concurrent open for same busid rejected");
        assert!(opening.lock().unwrap().try_start("1-3"), "distinct busid allowed");
        {
            let _guard = OpeningGuard { opening: &opening, busid: "1-2".into() };
            assert!(opening.lock().unwrap().busids.contains(&"1-2".to_owned()));
        }
        assert!(!opening.lock().unwrap().busids.contains(&"1-2".to_owned()), "guard releases busid on drop");
        assert!(opening.lock().unwrap().try_start("1-2"), "busid can be opened again after release");
        opening.lock().unwrap().finish("1-2");
        opening.lock().unwrap().finish("1-3");
        assert!(opening.lock().unwrap().busids.is_empty());
    }

    #[test]
    fn windows_gamepad_suspend_skips_storage_dac_mic_webcam_and_matches_controllers() {
        let iface = |class, subclass, protocol| UsbInterfaceClass { class, subclass, protocol };
        // Flash drive (Mass Storage 0x08): never suspends SDL gamepads.
        let flash = UsbClassInfo { device_class: 0, interfaces: vec![iface(0x08, 0x06, 0x50)] };
        assert!(!needs_gamepad_suspend(0x0781, 0x5583, &flash, false));
        // USB DAC / microphone with Audio (0x01) + auxiliary HID volume/mute buttons (0x03).
        let dac = UsbClassInfo {
            device_class: 0,
            interfaces: vec![iface(0x01, 0x01, 0x00), iface(0x01, 0x02, 0x00), iface(0x03, 0x00, 0x00)],
        };
        assert!(!needs_gamepad_suspend(0x1235, 0x8210, &dac, false));
        // Webcam with Video (0x0E) + Audio (0x01) + HID (0x03).
        let webcam = UsbClassInfo {
            device_class: 0xEF,
            interfaces: vec![iface(0x0E, 0x01, 0x00), iface(0x01, 0x01, 0x00), iface(0x03, 0x00, 0x00)],
        };
        assert!(!needs_gamepad_suspend(0x046D, 0x085C, &webcam, false));
        // Boot keyboard / mouse only: never suspends SDL gamepads.
        let keyboard = UsbClassInfo { device_class: 0, interfaces: vec![iface(0x03, 0x01, 0x01)] };
        assert!(!needs_gamepad_suspend(0x045E, 0x07B2, &keyboard, false));

        // DualSense (Sony 0x054C:0x0CE6) with Audio + HID: MUST suspend.
        assert!(needs_gamepad_suspend(0x054C, 0x0CE6, &dac, false));
        // Xbox One/Series controller (vendor-specific GIP 0xFF/0x47): MUST suspend.
        let xbox = UsbClassInfo { device_class: 0xFF, interfaces: vec![iface(0xFF, 0x47, 0xD0)] };
        assert!(needs_gamepad_suspend(0x045E, 0x0B12, &xbox, false));
        // Generic HID gamepad / fightstick from unknown vendor: MUST suspend.
        let generic_pad = UsbClassInfo { device_class: 0, interfaces: vec![iface(0x03, 0x00, 0x00)] };
        assert!(needs_gamepad_suspend(0x1234, 0x5678, &generic_pad, false));
        // Any currently attached SDL gamepad (even if unknown class): MUST suspend.
        assert!(needs_gamepad_suspend(0x9999, 0x0001, &flash, true));
    }
}
