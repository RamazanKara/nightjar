//! Controllers and USB forwarding on the desktop: a controller attached to the host over USB is
//! not also read here as a gamepad, and comes back as one as soon as the forwarding stops.
//!
//! A forwarded device holds a [`Claim`] from the moment Nightjar starts opening it until its
//! attachment ends. The device's close (detach, the stream ending, the host or the device
//! dropping the connection) releases it, and so do its drop and the end of the stream's USB
//! panel ([`Registry::release_owner`]), so a claim never outlives the forwarding; a crash ends
//! both, as the registry lives in this process only. [`Gamepads`](crate::gamepad::Gamepads)
//! looks at [`Registry::generation`] once per loop and pauses or resumes the pads [`plan`]
//! names: a pad is only ever paused while a claim matches it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use nightjar_core::usb::{wire, Completion, Transfer, Tunnel, UsbDevice};

/// A USB device being forwarded, as the picker names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forwarded {
    pub vid: u16,
    pub pid: u16,
    /// Linux's name for its port (`1-2.4`, [`crate::usb::busid`]).
    pub busid: String,
    /// The generation its claim made ([`Registry::claim`] sets it): a pad opened since then is
    /// never paused for it on a guess.
    pub since: u64,
    /// A person may play with it ([`Registry::takes_input`]).
    pub input: bool,
}

impl Forwarded {
    pub fn new(vid: u16, pid: u16, busid: &str) -> Self {
        Self { vid, pid, busid: busid.to_owned(), since: 0, input: false }
    }
}

/// A local gamepad as SDL describes it before opening it: its vendor and product and, where
/// the platform tells, the busid of the USB device it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PadIdentity {
    pub vid: u16,
    pub pid: u16,
    pub busid: Option<String>,
    /// The generation when it was opened here ([`Registry::generation`]); `u64::MAX` when not
    /// known, which no guess pauses.
    pub seen: u64,
}

#[derive(Default)]
struct Inner {
    /// (claim id, owner, opening, device).
    claims: Mutex<Vec<(u64, u64, bool, Forwarded)>>,
    next: AtomicU64,
    /// Bumped by every claim and release.
    generation: AtomicU64,
    /// The generation the gamepads last applied.
    applied: AtomicU64,
    /// Whether gamepads look at this registry at all (the desktop app's loops do).
    watched: AtomicBool,
}

/// The devices being forwarded now. The app uses [`Registry::global`] (the default); tests
/// make their own.
#[derive(Clone)]
pub struct Registry(Arc<Inner>);

impl Default for Registry {
    fn default() -> Self {
        Self::global()
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").field("generation", &self.generation()).finish()
    }
}

impl Registry {
    /// A registry of its own (tests).
    pub fn new() -> Self {
        Self(Arc::default())
    }

    /// The registry the USB panel claims in and the gamepads read.
    pub fn global() -> Self {
        static GLOBAL: OnceLock<Registry> = OnceLock::new();
        GLOBAL.get_or_init(Registry::new).clone()
    }

    fn claims(&self) -> std::sync::MutexGuard<'_, Vec<(u64, u64, bool, Forwarded)>> {
        self.0.claims.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bump(&self) -> u64 {
        self.0.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// A new owner id, for [`Self::claim`] and [`Self::release_owner`]: one per stream panel.
    pub fn owner(&self) -> u64 {
        self.0.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Marks `device` as forwarded by `owner` until the returned claim is released or dropped.
    pub fn claim(&self, owner: u64, device: Forwarded) -> Claim {
        self.claim_with(owner, device, false)
    }

    /// Marks `device` as opening for USB forwarding (`opening = true`): on Windows, gamepads
    /// temporarily release SDL's gamepad subsystem while the device is being opened/imported so
    /// SDL HIDAPI/DirectInput handles cannot keep `usbipd-win` from taking it (`#213`). Call
    /// [`Claim::finish_opening`] once opening/importing completes.
    pub fn claim_opening(&self, owner: u64, device: Forwarded) -> Claim {
        self.claim_with(owner, device, true)
    }

    fn claim_with(&self, owner: u64, mut device: Forwarded, opening: bool) -> Claim {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed) + 1;
        eprintln!("nightjar: USB {}: forwarded; a controller it is pauses here", device.busid);
        let generation = {
            let mut claims = self.claims();
            let generation = self.bump();
            device.since = generation;
            claims.push((id, owner, opening, device));
            generation
        };
        Claim { registry: self.clone(), id, generation, released: AtomicBool::new(false) }
    }

    fn release(&self, id: u64) {
        let removed = {
            let mut claims = self.claims();
            let before = claims.len();
            claims.retain(|(claim, _, _, _)| *claim != id);
            claims.len() != before
        };
        if removed { self.bump(); }
    }

    /// Releases every claim `owner` still holds: its stream ended, so none of them can still
    /// be forwarded, whatever still holds their devices.
    pub fn release_owner(&self, owner: u64) {
        let removed = {
            let mut claims = self.claims();
            let before = claims.len();
            claims.retain(|(_, by, _, _)| *by != owner);
            claims.len() != before
        };
        if removed {
            eprintln!("nightjar: USB: the stream's forwarding ended; its controllers come back");
            self.bump();
        }
    }

    /// Changes with every claim, opening transition, and release: one atomic load.
    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    /// Whether any claim is still in its initial open/import phase.
    pub fn any_opening(&self) -> bool {
        self.claims().iter().any(|(_, _, opening, _)| *opening)
    }

    /// Whether a controller, keyboard or mouse, or a device that may be one, is forwarded now.
    pub fn takes_input(&self) -> bool {
        self.claims().iter().any(|(_, _, _, device)| device.input)
    }

    /// The devices forwarded now.
    pub fn forwarded(&self) -> Vec<Forwarded> {
        self.claims().iter().map(|(_, _, _, device)| device.clone()).collect()
    }

    /// The gamepads look at this registry: claims wait for them ([`Claim::wait_applied`]).
    pub fn watch(&self) {
        if !self.0.watched.load(Ordering::Relaxed) { self.0.watched.store(true, Ordering::Release); }
    }

    /// The gamepads applied `generation`.
    pub fn applied(&self, generation: u64) {
        self.watch();
        self.0.applied.fetch_max(generation, Ordering::AcqRel);
    }
}

/// A device being forwarded; released once, by [`Claim::release`] or its drop.
pub struct Claim {
    registry: Registry,
    id: u64,
    generation: u64,
    released: AtomicBool,
}

impl std::fmt::Debug for Claim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Claim").field("id", &self.id).field("released", &self.released.load(Ordering::Relaxed)).finish()
    }
}

impl Claim {
    /// Marks the open/import phase complete so gamepads can resume non-forwarded controllers.
    pub fn finish_opening(&self) {
        let cleared = {
            let mut claims = self.registry.claims();
            if let Some(entry) = claims.iter_mut().find(|(id, _, _, _)| *id == self.id)
                && entry.2
            {
                entry.2 = false;
                true
            } else {
                false
            }
        };
        if cleared {
            self.registry.bump();
        }
    }

    fn takes_input(&self) {
        let mut claims = self.registry.claims();
        for claim in claims.iter_mut().filter(|(id, ..)| *id == self.id) {
            claim.3.input = true;
        }
    }

    pub fn release(&self) {
        if !self.released.swap(true, Ordering::AcqRel) {
            self.registry.release(self.id);
        }
    }

    /// Waits, at most `limit`, until the gamepads paused what this claim matches, so SDL has let
    /// go of the device before it is opened for forwarding. Returns at once when no gamepads
    /// look at the registry; whether they got to it in time.
    pub fn wait_applied(&self, limit: Duration) -> bool {
        if !self.registry.0.watched.load(Ordering::Acquire) { return true; }
        let until = Instant::now() + limit;
        while self.registry.0.applied.load(Ordering::Acquire) < self.generation {
            if Instant::now() >= until { return false; }
            std::thread::sleep(Duration::from_millis(4));
        }
        true
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.release();
    }
}

/// A forwarded device and its claim: closing or dropping it releases the claim, after the
/// device let go.
pub struct Arbitrated {
    device: Arc<dyn UsbDevice>,
    claim: Claim,
}

/// Vendors whose USB devices include gamepads/controllers (including composite pads that also
/// expose USB Audio interfaces, such as DualSense / DualShock 4).
pub(crate) fn is_known_controller_vendor(vid: u16) -> bool {
    matches!(
        vid,
        0x0079 // DragonRise / Mayflash
            | 0x044F // Thrustmaster
            | 0x045E // Microsoft (Xbox)
            | 0x054C // Sony (DualShock / DualSense)
            | 0x057E // Nintendo
            | 0x0C12 // Brook / Zeroplus
            | 0x0E6F // PDP
            | 0x0EB7 // Fanatec
            | 0x0F0D // Hori
            | 0x10F5 // Turtle Beach
            | 0x146B // BigBen / Nacon
            | 0x1532 // Razer
            | 0x20D6 // PowerA
            | 0x28DE // Valve (Steam Controller / Steam Deck)
            | 0x2DC8 // 8BitDo
            | 0x3285 // Nacon
            | 0x3537 // GameSir
    )
}

/// Whether a person may play with a device of this vendor and class (its first interface's, or 0
/// where the system doesn't tell): HID, a controller of the maker's own kind, or unknown. A
/// headset, a camera or a drive is none, unless its maker makes controllers with sound.
fn may_take_input(vid: u16, class: u8) -> bool {
    matches!(class, 0 | 0x03 | 0xFF) || is_known_controller_vendor(vid)
}

impl Arbitrated {
    pub fn wrap(device: Arc<dyn UsbDevice>, claim: Claim) -> Arc<dyn UsbDevice> {
        if may_take_input(device.describe().vendor, device.class()) {
            claim.takes_input();
            // Someone attached it, or plugged it in.
            crate::screen_rest::person_did_something();
        }
        Arc::new(Self { device, claim })
    }
}

impl UsbDevice for Arbitrated {
    fn describe(&self) -> wire::Device {
        self.device.describe()
    }

    fn class(&self) -> u8 {
        self.device.class()
    }

    fn submit(&self, transfer: Transfer, done: Completion) {
        self.device.submit(transfer, done);
    }

    fn unlink(&self, seqnum: u32) {
        self.device.unlink(seqnum);
    }

    fn close(&self) {
        self.device.close();
        self.claim.release();
    }

    fn give_back(&self) -> bool {
        let gave = self.device.give_back();
        if gave {
            self.claim.release();
        }
        gave
    }

    fn relay(&self) -> Option<std::io::Result<Arc<dyn Tunnel>>> {
        self.device.relay()
    }
}

/// Which pads to pause while `forwarded` devices are attached to the host, by position in
/// `pads` (every local gamepad, open or paused). A pad whose busid is known pauses when a
/// device of its vendor and product is forwarded from that busid. One whose busid isn't known
/// pauses only on a guess that can't hit another controller: it was open here before the
/// claim, it is the one pad of its vendor and product, and exactly one such device is
/// forwarded. A controller that arrives during the forwarding (another of the same model
/// waking up) is never paused on a guess.
pub fn paused(pads: &[PadIdentity], forwarded: &[Forwarded]) -> Vec<bool> {
    let same = |pad: &PadIdentity, device: &Forwarded| (pad.vid, pad.pid) == (device.vid, device.pid);
    pads.iter()
        .map(|pad| match &pad.busid {
            Some(busid) => forwarded.iter().any(|device| same(pad, device) && device.busid == *busid),
            None => {
                let model = |p: &&PadIdentity| (p.vid, p.pid) == (pad.vid, pad.pid);
                let models_here = pads.iter().filter(model).count();
                let models_forwarded = forwarded.iter().filter(|device| same(pad, device)).count();
                let claimed_after_it = forwarded.iter().any(|device| same(pad, device) && device.since > pad.seen);
                // A busid-known pad of this model that is forwarded accounts for the claim.
                let accounted = pads.iter().filter(model).any(|p| p.busid.as_ref().is_some_and(|b| forwarded.iter().any(|d| same(p, d) && d.busid == *b)));
                (pad.vid, pad.pid) != (0, 0) && models_here == 1 && models_forwarded == 1 && claimed_after_it && !accounted
            }
        })
        .collect()
}

/// What the gamepads do after the forwarded devices changed: the open pads to pause and the
/// paused ones to reopen, by their ids.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan<K> {
    pub pause: Vec<K>,
    pub resume: Vec<K>,
}

/// The [`Plan`] for `open` and `paused` pads (id and identity) while `forwarded` are attached.
pub fn plan<K: Copy>(open: &[(K, PadIdentity)], paused_pads: &[(K, PadIdentity)], forwarded: &[Forwarded]) -> Plan<K> {
    let identities: Vec<PadIdentity> = open.iter().chain(paused_pads).map(|(_, identity)| identity.clone()).collect();
    let pause = paused(&identities, forwarded);
    let (open_pause, paused_pause) = pause.split_at(open.len());
    Plan {
        pause: open.iter().zip(open_pause).filter(|(_, p)| **p).map(|((id, _), _)| *id).collect(),
        resume: paused_pads.iter().zip(paused_pause).filter(|(_, p)| !**p).map(|((id, _), _)| *id).collect(),
    }
}

/// The busid of the USB device a sysfs path lies under: the step right before that device's
/// first interface (`.../usb1/1-2/1-2.4/1-2.4:1.0/...` is `1-2.4`).
pub fn busid_in_sysfs_path(path: &str) -> Option<String> {
    let steps: Vec<&str> = path.split('/').collect();
    steps.windows(2).find_map(|pair| {
        let (device, next) = (pair[0], pair[1]);
        let looks_like_busid = device.split_once('-').is_some_and(|(bus, ports)| {
            !bus.is_empty() && bus.bytes().all(|b| b.is_ascii_digit()) && !ports.is_empty() && ports.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        });
        (looks_like_busid && next.strip_prefix(device).is_some_and(|rest| rest.starts_with(':'))).then(|| device.to_owned())
    })
}

/// The busid of the USB device behind SDL's path for a gamepad (`/dev/input/event5`,
/// `/dev/hidraw3`), read from sysfs.
#[cfg(target_os = "linux")]
pub fn busid_of_path(path: &str) -> Option<String> {
    let name = std::path::Path::new(path).file_name()?.to_str()?;
    let class = if name.starts_with("hidraw") { "hidraw" } else if name.starts_with("event") || name.starts_with("js") { "input" } else { return None };
    let real = std::fs::canonicalize(format!("/sys/class/{class}/{name}")).ok()?;
    busid_in_sysfs_path(real.to_str()?)
}

/// Extracts a Windows PnP device instance id (`HID\VID_...&PID_...\...`) from a device interface
/// path (`\\?\HID#VID_...&PID_...#...#{guid}`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn windows_instance_id_from_device_path(path: &str) -> Option<String> {
    let body = path.strip_prefix(r"\\?\").or_else(|| path.strip_prefix(r"\\.\"))?;
    let without_guid = body.rsplit_once("#{").map_or(body, |(head, _)| head);
    let id = without_guid.replace('#', "\\");
    (id.matches('\\').count() >= 2).then_some(id)
}

/// Walks the Windows PnP tree from a HID/gamepad device interface path to its parent USB node
/// without opening any device handles, returning Nightjar's `busid` when unique for `(vid, pid, ports)`.
#[cfg(windows)]
pub fn busid_of_path(path: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows::Win32::Devices::Properties::{DEVPKEY_Device_LocationPaths, DEVPROPTYPE};

    fn wide_strings(buffer: &[u8]) -> Vec<String> {
        let units: Vec<u16> = buffer.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        units.split(|&u| u == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }

    let instance_id = windows_instance_id_from_device_path(path)?;
    let wide_id: Vec<u16> = instance_id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide_id` is NUL-terminated UTF-16 and CfgMgr32 reads only PnP metadata.
    let (vid, pid, ports) = unsafe {
        let mut devinst = 0u32;
        if CM_Locate_DevNodeW(&mut devinst, PCWSTR(wide_id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
            return None;
        }
        let mut found = None;
        for _ in 0..8 {
            let mut id_buf = [0u16; 512];
            if CM_Get_Device_IDW(devinst, &mut id_buf, 0) == CR_SUCCESS {
                let id = String::from_utf16_lossy(&id_buf[..id_buf.iter().position(|&u| u == 0).unwrap_or(id_buf.len())]);
                if let Some((vid, pid, None)) = crate::usb_winusb::parse_instance_id(&id) {
                    let mut prop_type = DEVPROPTYPE::default();
                    let mut buf = vec![0u8; 4096];
                    let mut size = buf.len() as u32;
                    if CM_Get_DevNode_PropertyW(
                        devinst,
                        &DEVPKEY_Device_LocationPaths,
                        &mut prop_type,
                        Some(buf.as_mut_ptr()),
                        &mut size,
                        0,
                    ) == CR_SUCCESS
                    {
                        let len = (size as usize).min(buf.len());
                        let paths = wide_strings(&buf[..len]);
                        if let Some(ports) = crate::usb_winusb::location(&paths, false) {
                            found = Some((vid, pid, ports));
                            break;
                        }
                    }
                }
            }
            let mut parent = 0u32;
            if CM_Get_Parent(&mut parent, devinst, 0) != CR_SUCCESS || parent == devinst {
                break;
            }
            devinst = parent;
        }
        found?
    };

    use rusb::UsbContext;
    const BUS_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(2);
    const BUS_MISS_RETRY: std::time::Duration = std::time::Duration::from_millis(250);

    struct CachedBusDevice {
        vid: u16,
        pid: u16,
        ports: Vec<u8>,
        bus: u8,
    }
    struct WindowsBusCache {
        context: Option<rusb::Context>,
        snapshot: Option<(std::time::Instant, Vec<CachedBusDevice>)>,
        last_error: Option<std::time::Instant>,
    }
    static CACHE: std::sync::OnceLock<std::sync::Mutex<WindowsBusCache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        std::sync::Mutex::new(WindowsBusCache {
            context: None,
            snapshot: None,
            last_error: None,
        })
    });
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let match_in = |list: &[CachedBusDevice]| -> Option<u8> {
        let mut matches = list
            .iter()
            .filter(|d| (d.vid, d.pid) == (vid, pid) && d.ports == ports);
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(first.bus)
    };
    if let Some((captured, list)) = guard.snapshot.as_ref()
        && now.saturating_duration_since(*captured) < BUS_CACHE_TTL
        && let Some(bus) = match_in(list)
    {
        return Some(crate::usb::busid(bus, &ports));
    }
    if guard
        .snapshot
        .as_ref()
        .is_some_and(|(captured, _)| now.saturating_duration_since(*captured) < BUS_MISS_RETRY)
        || guard
            .last_error
            .is_some_and(|t| now.saturating_duration_since(t) < BUS_CACHE_TTL)
    {
        return None;
    }
    if guard.context.is_none() {
        match rusb::Context::new() {
            Ok(ctx) => guard.context = Some(ctx),
            Err(_) => {
                guard.last_error = Some(now);
                return None;
            }
        }
    }
    let devices = match guard.context.as_ref().and_then(|ctx| ctx.devices().ok()) {
        Some(devices) => devices,
        None => {
            guard.context = None;
            guard.last_error = Some(now);
            return None;
        }
    };
    guard.last_error = None;
    let list: Vec<CachedBusDevice> = devices
        .iter()
        .filter_map(|d| {
            let desc = d.device_descriptor().ok()?;
            let dev_ports = d.port_numbers().ok()?;
            Some(CachedBusDevice {
                vid: desc.vendor_id(),
                pid: desc.product_id(),
                ports: dev_ports,
                bus: d.bus_number(),
            })
        })
        .collect();
    let bus = match_in(&list);
    guard.snapshot = Some((now, list));
    bus.map(|b| crate::usb::busid(b, &ports))
}

/// Other desktops don't tell which port a gamepad is on: [`paused`] goes by vendor and product.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn busid_of_path(_path: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests;
