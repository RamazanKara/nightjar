//! libusb-backed USB/IP device transport, standard control requests, and configuration state.

use std::collections::{HashMap, VecDeque};
use std::ffi::{c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nightjar_core::usb::{wire, Completion, Direction, IsoPacket, Reply, Transfer, UsbDevice};
use rusb::constants::{
    LIBUSB_ERROR_INTERRUPTED, LIBUSB_ERROR_NO_DEVICE, LIBUSB_ERROR_NOT_SUPPORTED,
    LIBUSB_ERROR_OVERFLOW, LIBUSB_ERROR_PIPE, LIBUSB_ERROR_TIMEOUT,
    LIBUSB_TRANSFER_COMPLETED, LIBUSB_TRANSFER_TYPE_BULK, LIBUSB_TRANSFER_TYPE_INTERRUPT,
    LIBUSB_TRANSFER_TYPE_ISOCHRONOUS,
};
use rusb::{TransferType, UsbContext};

use super::iso::{iso_plan, libusb_transfer_status, pack_iso_reply, CompletedPacket, IsoTransferPool};

/// How long a control transfer may take (`CONTROL_TIMEOUT_MS` for async libusb control URBs).
const CONTROL_TIMEOUT_MS: c_uint = 5_000;
/// Timeout for a single isochronous transfer in milliseconds.
const ISO_TIMEOUT_MS: c_uint = 5_000;
/// Maximum concurrent in-flight isochronous transfers per endpoint lane.
const MAX_ISO_IN_FLIGHT: usize = 8;
/// Bounded grace when waiting for a cancelled transfer to unwind before abandoning the lane.
const ABANDON_AFTER: Duration = Duration::from_secs(5);
const URB_ZERO_PACKET: u32 = 0x40;
const CONTROL_SETUP_BYTES: usize = 8;

/// Something that lasts as long as the device is taken, and drops once its interfaces are let go.
pub type Kept = Box<dyn std::any::Any + Send>;

/// Opens `device` through libusb, claims its active configuration's interfaces, and wraps it as a
/// [`UsbDevice`] that holds `kept` until it lets go of them.
pub fn open_device(
    device: &rusb::Device<rusb::Context>,
    busid: &str,
    vid: u16,
    pid: u16,
    kept: Option<Kept>,
) -> rusb::Result<Arc<dyn UsbDevice>> {
    let descriptor = device.device_descriptor()?;
    let handle = device.open()?;
    // Linux: usb-storage, usbhid and the like let go while it is attached and take it back after.
    match handle.set_auto_detach_kernel_driver(true) {
        Ok(()) | Err(rusb::Error::NotSupported) => {}
        Err(e) => return Err(e),
    }
    let configuration = handle.active_configuration()?;
    let config = device.active_config_descriptor()?;
    let active_alt = AltConfig::from_descriptor(&config);
    let mut configs = HashMap::new();
    let mut alt_configs = HashMap::new();
    for index in 0..descriptor.num_configurations() {
        match device.config_descriptor(index) {
            Ok(c) if c.number() == configuration => continue,
            Ok(c) => {
                let alt = AltConfig::from_descriptor(&c);
                configs.insert(
                    c.number(),
                    Config { interfaces: c.interfaces().map(|i| i.number()).collect(), endpoints: alt.initial_endpoints() },
                );
                alt_configs.insert(c.number(), alt);
            }
            Err(e) => eprintln!("nightjar: USB {busid}: configuration descriptor {index} could not be read: {e}"),
        }
    }
    let interfaces: Vec<u8> = config.interfaces().map(|i| i.number()).collect();
    let mut state = DeviceState::new(configuration, &interfaces, active_alt, configs, alt_configs);
    state.kept = kept;
    let class = match descriptor.class_code() {
        0 => config.interfaces().next().and_then(|i| i.descriptors().next()).map_or(0, |s| s.class_code()),
        class => class,
    };
    let version = descriptor.device_version();
    let bcd_device = (u16::from(version.0 / 10) << 12) | (u16::from(version.0 % 10) << 8) | (u16::from(version.1) << 4) | u16::from(version.2);
    let described = wire::Device {
        path: format!("/libusb/{busid}"),
        busid: busid.to_owned(),
        busnum: u32::from(device.bus_number()),
        devnum: u32::from(device.address()),
        speed: speed(device.speed()),
        vendor: vid,
        product: pid,
        bcd_device,
        class: descriptor.class_code(),
        subclass: descriptor.sub_class_code(),
        protocol: descriptor.protocol_code(),
        configuration,
        configurations: descriptor.num_configurations(),
        interfaces: config.num_interfaces(),
    };
    let opened = Libusb {
        inner: Arc::new(Inner {
            iso_pools: Mutex::new(IsoTransferPool::default()),
            handle,
            described,
            class,
            state: Mutex::new(state),
            closed: AtomicBool::new(false),
            warned_iso: AtomicBool::new(false),
            sched: Mutex::new(Sched::default()),
            event_wake: Condvar::new(),
            ctrl_wake: Condvar::new(),
            unlink_wake: Condvar::new(),
        }),
    };
    claim(&opened.inner.handle, &mut opened.inner.state().inner, &interfaces)?;
    Ok(Arc::new(opened))
}

/// libusb's speed as USB/IP numbers it: 1 low, 2 full, 3 high, 5 super, 6 super+.
fn speed(speed: rusb::Speed) -> u32 {
    match speed {
        rusb::Speed::Low => 1,
        rusb::Speed::Full => 2,
        rusb::Speed::High => 3,
        rusb::Speed::Super => 5,
        rusb::Speed::SuperPlus => 6,
        _ => 0,
    }
}

/// Endpoints indexed by `(interface, alt_setting)` so alternate settings never overwrite each other.
#[derive(Clone, Default)]
struct AltConfig {
    /// `(interface, alt_setting)` -> endpoint address -> `(TransferType, max_packet_size)`.
    settings: HashMap<(u8, u8), HashMap<u8, (TransferType, u16)>>,
    /// Default alternate setting per interface (0 when present, else lowest setting number).
    defaults: HashMap<u8, u8>,
}

impl AltConfig {
    fn from_descriptor(config: &rusb::ConfigDescriptor) -> Self {
        let mut out = Self::default();
        for interface in config.interfaces() {
            let iface = interface.number();
            for setting in interface.descriptors() {
                let alt = setting.setting_number();
                out.add_setting(
                    iface,
                    alt,
                    setting.endpoint_descriptors().map(|ep| (ep.address(), (ep.transfer_type(), ep.max_packet_size() & 0x7ff))),
                );
            }
        }
        out
    }

    fn add_setting(&mut self, interface: u8, alt_setting: u8, endpoints: impl IntoIterator<Item = (u8, (TransferType, u16))>) {
        let default = self.defaults.entry(interface).or_insert(alt_setting);
        if alt_setting < *default { *default = alt_setting; }
        let entry = self.settings.entry((interface, alt_setting)).or_default();
        entry.extend(endpoints);
    }

    /// Active endpoints for every interface under its selected (or default alt 0) setting.
    fn active_endpoints(&self, active_alts: &HashMap<u8, u8>) -> HashMap<u8, (TransferType, u16)> {
        let mut out = HashMap::new();
        for (&iface, &default_alt) in &self.defaults {
            let alt = active_alts.get(&iface).copied().unwrap_or(default_alt);
            if let Some(eps) = self.settings.get(&(iface, alt)) {
                out.extend(eps.iter().map(|(&addr, &info)| (addr, info)));
            }
        }
        out
    }

    /// Endpoints for the initial default alternate settings (alt 0 on each interface).
    fn initial_endpoints(&self) -> HashMap<u8, (TransferType, u16)> {
        self.active_endpoints(&HashMap::new())
    }
}

/// A standard request the driver sends that changes the device's state, which libusb has to
/// do itself (Windows refuses them as plain control transfers).
#[derive(Debug, PartialEq, Eq)]
pub enum Standard {
    SetConfiguration(u8),
    SetInterface { interface: u8, setting: u8 },
    ClearHalt(u8),
    /// SET_FEATURE(PORT_RESET) to the device's port, which the host's driver sends to recover
    /// it, as Linux's USB/IP host takes it: the device is reset here.
    PortReset,
}

pub fn standard(setup: &[u8; 8]) -> Option<Standard> {
    let value = u16::from_le_bytes([setup[2], setup[3]]);
    let index = u16::from_le_bytes([setup[4], setup[5]]);
    match (setup[0], setup[1]) {
        (0x00, 9) => Some(Standard::SetConfiguration(value as u8)),
        (0x01, 11) => Some(Standard::SetInterface { interface: index as u8, setting: value as u8 }),
        (0x02, 1) if value == 0 => Some(Standard::ClearHalt(index as u8)),
        (0x23, 3) if value == 4 => Some(Standard::PortReset),
        _ => None,
    }
}

/// A libusb return code as USB/IP's negated errno.
pub fn errno(code: i32) -> i32 {
    match code {
        LIBUSB_ERROR_PIPE => wire::EPIPE,
        LIBUSB_ERROR_NO_DEVICE => wire::ENODEV,
        LIBUSB_ERROR_OVERFLOW => wire::EOVERFLOW,
        LIBUSB_ERROR_TIMEOUT => wire::ETIMEDOUT,
        _ => wire::EPROTO,
    }
}

pub fn rusb_errno(e: rusb::Error) -> i32 {
    match e {
        rusb::Error::Pipe => wire::EPIPE,
        rusb::Error::NoDevice => wire::ENODEV,
        rusb::Error::Overflow => wire::EOVERFLOW,
        rusb::Error::Timeout => wire::ETIMEDOUT,
        _ => wire::EPROTO,
    }
}

/// One of the device's configurations: its interfaces and endpoints.
#[derive(Clone)]
pub struct Config {
    pub interfaces: Vec<u8>,
    pub endpoints: HashMap<u8, (TransferType, u16)>,
}

pub struct State {
    /// The configuration the host sees; 0 after it unconfigured the device.
    pub configuration: u8,
    /// The configuration the device is in: unconfiguring only hides it (see [`set_configuration`]).
    pub active: u8,
    pub claimed: Vec<u8>,
    pub endpoints: HashMap<u8, (TransferType, u16)>,
    pub configs: HashMap<u8, Config>,
    pub closed: bool,
}

/// What changing the configuration and resetting the device need of a libusb handle.
pub trait Configure {
    fn claim_interface(&self, interface: u8) -> rusb::Result<()>;
    fn release_interface(&self, interface: u8) -> rusb::Result<()>;
    fn set_auto_detach_kernel_driver(&self, on: bool) -> rusb::Result<()>;
    fn attach_kernel_driver(&self, interface: u8) -> rusb::Result<()>;
    fn set_active_configuration(&self, value: u8) -> rusb::Result<()>;
    fn reset(&self) -> rusb::Result<()>;
}

impl Configure for rusb::DeviceHandle<rusb::Context> {
    fn claim_interface(&self, interface: u8) -> rusb::Result<()> {
        rusb::DeviceHandle::claim_interface(self, interface)
    }
    fn release_interface(&self, interface: u8) -> rusb::Result<()> {
        rusb::DeviceHandle::release_interface(self, interface)
    }
    fn set_auto_detach_kernel_driver(&self, on: bool) -> rusb::Result<()> {
        rusb::DeviceHandle::set_auto_detach_kernel_driver(self, on)
    }
    fn attach_kernel_driver(&self, interface: u8) -> rusb::Result<()> {
        rusb::DeviceHandle::attach_kernel_driver(self, interface)
    }
    fn set_active_configuration(&self, value: u8) -> rusb::Result<()> {
        rusb::DeviceHandle::set_active_configuration(self, value)
    }
    fn reset(&self) -> rusb::Result<()> {
        rusb::DeviceHandle::reset(self)
    }
}

/// Claims each of `interfaces` not claimed yet; on a failure lets go of every one.
fn claim(handle: &impl Configure, state: &mut State, interfaces: &[u8]) -> rusb::Result<()> {
    for &interface in interfaces {
        if state.claimed.contains(&interface) { continue; }
        if let Err(e) = handle.claim_interface(interface) {
            for &claimed in &state.claimed { let _ = handle.release_interface(claimed); }
            state.claimed.clear();
            // The device keeps its active configuration. Hide it from the host
            // until a repeated SET_CONFIGURATION claims all interfaces.
            state.configuration = 0;
            state.endpoints.clear();
            return Err(e);
        }
        state.claimed.push(interface);
    }
    Ok(())
}

fn release(handle: &impl Configure, state: &mut State, busid: &str) {
    for interface in std::mem::take(&mut state.claimed) {
        if let Err(e) = handle.release_interface(interface) {
            eprintln!("nightjar: USB {busid}: releasing interface {interface} failed: {e}");
        }
    }
}

/// libusb puts the kernel's drivers back on interfaces it lets go of (Linux); `on` false keeps
/// them off.
fn auto_detach(handle: &impl Configure, on: bool, busid: &str) {
    match handle.set_auto_detach_kernel_driver(on) {
        Ok(()) | Err(rusb::Error::NotSupported) => {}
        Err(e) => eprintln!("nightjar: USB {busid}: turning the kernel driver's detach {} failed: {e}", if on { "on" } else { "off" }),
    }
}

/// SET_CONFIGURATION from the host. Unconfiguring (0) only hides the configuration until the
/// host sets one again: WinUSB can't unconfigure, and Linux won't while interfaces are
/// claimed. A real change lets go of the old interfaces without giving them back to the
/// kernel's drivers (Linux refuses the change while a driver is bound), and when the device
/// refuses it claims them again, so the old configuration still works.
pub fn set_configuration(handle: &impl Configure, state: &mut State, value: u8, busid: &str) -> Reply {
    if value == state.configuration {
        return Reply::sent(0);
    }
    if value == 0 {
        state.configuration = 0;
        state.endpoints.clear();
        return Reply::sent(0);
    }
    let Some(config) = state.configs.get(&value).cloned() else { return Reply::failed(wire::EINVAL) };
    if value != state.active {
        auto_detach(handle, false, busid);
        let old = state.claimed.clone();
        release(handle, state, busid);
        let set = handle.set_active_configuration(value);
        auto_detach(handle, true, busid);
        if let Err(e) = set {
            eprintln!("nightjar: USB {busid}: configuration {value} failed: {e}; staying in {}", state.active);
            if let Err(again) = claim(handle, state, &old) {
                eprintln!("nightjar: USB {busid}: configuration {}'s interfaces could not be claimed again: {again}", state.active);
            }
            return Reply::failed(rusb_errno(e));
        }
        state.active = value;
    }
    state.configuration = value;
    state.endpoints = config.endpoints;
    match claim(handle, state, &config.interfaces) {
        Ok(()) => Reply::sent(0),
        Err(e) => Reply::failed(rusb_errno(e)),
    }
}

/// A port reset from the host. libusb claims the interfaces again after a reset; claiming
/// them here too (a no-op for one claimed already) checks that it did.
pub fn reset_port(handle: &impl Configure, state: &mut State, busid: &str) -> Reply {
    match handle.reset() {
        Ok(()) => {}
        // The device came back as another one, which this handle no longer reaches.
        Err(rusb::Error::NotFound | rusb::Error::NoDevice) => {
            eprintln!("nightjar: USB {busid}: the device went away when it was reset");
            return Reply::failed(wire::ENODEV);
        }
        Err(e) => {
            eprintln!("nightjar: USB {busid}: resetting the device failed: {e}");
            return Reply::failed(rusb_errno(e));
        }
    }
    let interfaces = state.configs.get(&state.active).map(|c| c.interfaces.clone()).unwrap_or_default();
    state.claimed.clear();
    match claim(handle, state, &interfaces) {
        Ok(()) => Reply::sent(0),
        Err(e) => {
            eprintln!("nightjar: USB {busid}: the interfaces could not be claimed again after a reset: {e}");
            Reply::failed(rusb_errno(e))
        }
    }
}

/// Full libusb device state: base configuration/claims plus per-`(interface, alt_setting)` endpoints.
struct DeviceState {
    inner: State,
    alt_configs: HashMap<u8, AltConfig>,
    active_alts: HashMap<u8, u8>,
    kept: Option<Kept>,
}

impl DeviceState {
    fn new(
        configuration: u8,
        interfaces: &[u8],
        active_alt: AltConfig,
        mut configs: HashMap<u8, Config>,
        mut alt_configs: HashMap<u8, AltConfig>,
    ) -> Self {
        // The active descriptor is already known even if a later indexed read failed.
        let endpoints = active_alt.initial_endpoints();
        configs.insert(configuration, Config { interfaces: interfaces.to_vec(), endpoints: endpoints.clone() });
        alt_configs.insert(configuration, active_alt);
        Self {
            inner: State {
                configuration,
                active: configuration,
                claimed: Vec::new(),
                endpoints,
                configs,
                closed: false,
            },
            alt_configs,
            active_alts: HashMap::new(),
            kept: None,
        }
    }
}

/// Alternate-setting selection on a libusb handle (kept separate from [`Configure`] for test fakes).
trait SetInterface {
    fn set_alternate_setting(&self, interface: u8, setting: u8) -> rusb::Result<()>;
}

impl SetInterface for rusb::DeviceHandle<rusb::Context> {
    fn set_alternate_setting(&self, interface: u8, setting: u8) -> rusb::Result<()> {
        rusb::DeviceHandle::set_alternate_setting(self, interface, setting)
    }
}

/// SET_INTERFACE from the host: switches `interface` to `setting` and refreshes `state.inner.endpoints`
/// on success so transfers use the newly selected alternate setting's transfer type and packet size.
fn set_interface(handle: &impl SetInterface, state: &mut DeviceState, interface: u8, setting: u8) -> Reply {
    if let Err(e) = handle.set_alternate_setting(interface, setting) {
        return Reply::failed(rusb_errno(e));
    }
    state.active_alts.insert(interface, setting);
    let cfg = state.inner.configuration;
    if let Some(alt_config) = state.alt_configs.get(&cfg) {
        state.inner.endpoints = alt_config.active_endpoints(&state.active_alts);
    }
    Reply::sent(0)
}

/// Marks the device closed and releases all claimed interfaces once (idempotent across `close` and `Drop`).
///
/// On Linux the drivers come back only once every interface is free. libusb would put each one
/// back as its interface is let go, but a driver that works with several (sound, a webcam, a
/// serial port) fails on the first while the others are still claimed, and stays off.
fn close_state(handle: &impl Configure, state: &mut State, busid: &str) {
    state.closed = true;
    let taken = if cfg!(target_os = "linux") { state.claimed.clone() } else { Vec::new() };
    if !taken.is_empty() { auto_detach(handle, false, busid); }
    release(handle, state, busid);
    for interface in taken {
        match handle.attach_kernel_driver(interface) {
            // No driver wants it, or one that came back before has it already.
            Ok(()) | Err(rusb::Error::NotFound | rusb::Error::Busy | rusb::Error::NoDevice) => {}
            Err(e) => eprintln!("nightjar: USB {busid}: interface {interface} could not be given back to its driver: {e}"),
        }
    }
}

fn should_add_zero_packet(transfer_flags: u32, data_len: usize, max_packet: u16) -> bool {
    transfer_flags & URB_ZERO_PACKET != 0
        && data_len > 0
        && max_packet > 0
        && data_len.is_multiple_of(usize::from(max_packet))
}

#[derive(Debug, PartialEq, Eq)]
enum AsyncStep {
    SubmitZlp { reported_sent: u32 },
    Done(Reply),
}

struct BulkStep {
    direction: Direction,
    status: c_int,
    actual_length: usize,
    buffer: Vec<u8>,
    cancelled: bool,
    needs_zlp: bool,
    is_zlp_followup: bool,
    reported_sent: u32,
}

fn complete_bulk_or_interrupt(mut step: BulkStep) -> AsyncStep {
    if step.cancelled {
        return AsyncStep::Done(Reply::failed(wire::ECONNRESET));
    }
    if step.status != LIBUSB_TRANSFER_COMPLETED {
        return AsyncStep::Done(Reply::failed(libusb_transfer_status(step.status)));
    }
    match step.direction {
        Direction::In => {
            let actual = step.actual_length.min(step.buffer.len());
            step.buffer.truncate(actual);
            AsyncStep::Done(Reply::read(step.buffer))
        }
        Direction::Out => {
            if step.is_zlp_followup {
                AsyncStep::Done(Reply::sent(step.reported_sent))
            } else {
                let actual = step.actual_length.min(step.buffer.len());
                if step.needs_zlp && actual == step.buffer.len() && !step.buffer.is_empty() {
                    AsyncStep::SubmitZlp {
                        reported_sent: actual as u32,
                    }
                } else {
                    AsyncStep::Done(Reply::sent(actual as u32))
                }
            }
        }
    }
}

fn complete_control_transfer(
    is_in: bool,
    status: c_int,
    actual_length: usize,
    mut buffer: Vec<u8>,
    cancelled: bool,
) -> Reply {
    if cancelled {
        return Reply::failed(wire::ECONNRESET);
    }
    if status != LIBUSB_TRANSFER_COMPLETED {
        return Reply::failed(libusb_transfer_status(status));
    }
    if is_in {
        let data_cap = buffer.len().saturating_sub(CONTROL_SETUP_BYTES);
        let actual = actual_length.min(data_cap);
        let mut data = Vec::with_capacity(actual);
        data.extend_from_slice(&buffer[CONTROL_SETUP_BYTES..CONTROL_SETUP_BYTES + actual]);
        Reply::read(data)
    } else {
        let data_cap = buffer.len().saturating_sub(CONTROL_SETUP_BYTES);
        let _ = &mut buffer;
        Reply::sent(actual_length.min(data_cap) as u32)
    }
}

enum PendingKind {
    BulkOrInterrupt {
        address: u8,
        kind: TransferType,
        direction: Direction,
        buffer: Vec<u8>,
        needs_zlp: bool,
    },
    Iso {
        address: u8,
        direction: Direction,
        max_total: u32,
        asked: Vec<IsoPacket>,
        buffer: Vec<u8>,
    },
}

struct PendingAsync {
    seqnum: u32,
    lane: (u8, Direction),
    is_iso: bool,
    done: Completion,
    kind: PendingKind,
}

#[derive(Default)]
struct Lane {
    active: usize,
    active_is_iso: bool,
    abandoned: usize,
    queued: VecDeque<PendingAsync>,
}

impl Lane {
    fn can_start(&self, next_is_iso: bool) -> bool {
        if self.abandoned > 0 {
            return false;
        }
        if self.active == 0 {
            return true;
        }
        self.active_is_iso && next_is_iso && self.active < MAX_ISO_IN_FLIGHT
    }

    fn push_or_ready(&mut self, job: PendingAsync) -> Option<PendingAsync> {
        if self.queued.is_empty() && self.can_start(job.is_iso) {
            Some(job)
        } else {
            self.queued.push_back(job);
            None
        }
    }

    fn pop_ready(&mut self) -> Option<PendingAsync> {
        let next = self.queued.front()?;
        if self.can_start(next.is_iso) {
            self.queued.pop_front()
        } else {
            None
        }
    }
}

struct CtrlJob {
    transfer: Transfer,
    done: Completion,
}

struct InFlightEntry {
    lane: Option<(u8, Direction)>,
    cancelled: bool,
    abandoned: bool,
    current: Arc<ActiveTransfer>,
}

#[derive(Default)]
struct Sched {
    closed: bool,
    stop_events: bool,
    in_flight: usize,
    lanes: HashMap<(u8, Direction), Lane>,
    ctrl_queue: VecDeque<CtrlJob>,
    ctrl_active: Option<u32>,
    ctrl_abandoned: usize,
    in_flight_map: HashMap<u32, InFlightEntry>,
    event_thread: Option<std::thread::JoinHandle<()>>,
    ctrl_thread: Option<std::thread::JoinHandle<()>>,
}

struct ActiveGate {
    submitted: bool,
    cancelled: bool,
}

enum ActivePayloadKind {
    BulkOrInterrupt {
        address: u8,
        kind: TransferType,
        direction: Direction,
        needs_zlp: bool,
        is_zlp_followup: bool,
        reported_sent: u32,
    },
    Iso {
        direction: Direction,
        max_total: u32,
        asked: Vec<IsoPacket>,
    },
    Control {
        is_in: bool,
        ctrl_done: Arc<(Mutex<bool>, Condvar)>,
    },
}

struct ActivePayload {
    buffer: Vec<u8>,
    done: Completion,
    kind: ActivePayloadKind,
}

struct ActiveTransfer {
    raw: *mut rusb::ffi::libusb_transfer,
    iso_cap: usize,
    recycle_raw: AtomicBool,
    gate: Mutex<ActiveGate>,
    inner: Arc<Inner>,
    seqnum: u32,
    lane: Option<(u8, Direction)>,
    payload: Mutex<Option<ActivePayload>>,
}

// SAFETY: `raw` is exclusively owned by `ActiveTransfer` (written before submission under `gate`,
// cancelled under `gate`, read inside `on_transfer_complete` before releasing `ActiveTransfer`, and
// freed or returned to `Inner`'s pool once in `Drop` when all `Arc`s drop).
unsafe impl Send for ActiveTransfer {}
unsafe impl Sync for ActiveTransfer {}

impl Drop for ActiveTransfer {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            if self.iso_cap > 0
                && self.recycle_raw.load(Ordering::Acquire)
                && !self.inner.closed.load(Ordering::Acquire)
            {
                self.inner.iso_pools().put_raw(self.raw, self.iso_cap);
            } else {
                // SAFETY: every `Arc<ActiveTransfer>` reference (submitter, unlink, callback) has dropped.
                unsafe { rusb::ffi::libusb_free_transfer(self.raw) };
            }
        }
    }
}

struct Inner {
    // Declared before `handle` so pooled `libusb_transfer` structures are freed before `libusb_close`.
    iso_pools: Mutex<IsoTransferPool>,
    handle: rusb::DeviceHandle<rusb::Context>,
    described: wire::Device,
    class: u8,
    state: Mutex<DeviceState>,
    closed: AtomicBool,
    warned_iso: AtomicBool,
    sched: Mutex<Sched>,
    event_wake: Condvar,
    ctrl_wake: Condvar,
    unlink_wake: Condvar,
}

struct Libusb {
    inner: Arc<Inner>,
}

struct BulkBuild {
    seqnum: u32,
    lane: (u8, Direction),
    address: u8,
    kind: TransferType,
    direction: Direction,
    buffer: Vec<u8>,
    needs_zlp: bool,
    is_zlp_followup: bool,
    reported_sent: u32,
    done: Completion,
}

struct IsoBuild {
    seqnum: u32,
    lane: (u8, Direction),
    address: u8,
    direction: Direction,
    max_total: u32,
    asked: Vec<IsoPacket>,
    buffer: Vec<u8>,
    done: Completion,
}

struct RetireOutcome {
    next_batch: Vec<(Arc<ActiveTransfer>, bool)>,
    next_failures: Vec<(Completion, i32)>,
    emptied: bool,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, DeviceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn iso_pools(&self) -> MutexGuard<'_, IsoTransferPool> {
        self.iso_pools.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_iso_buffer(&self, transfer: &Transfer, total: usize) -> Vec<u8> {
        self.iso_pools().take_buffer(transfer.direction, total, &transfer.data, &transfer.iso)
    }

    fn put_iso_buffer(&self, buffer: Vec<u8>) {
        self.iso_pools().put_buffer(buffer);
    }

    fn sched(&self) -> MutexGuard<'_, Sched> {
        self.sched.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn interrupt_events(&self) {
        // SAFETY: `self.handle` keeps its `rusb::Context` alive for all of `Inner`'s lifetime.
        unsafe { rusb::ffi::libusb_interrupt_event_handler(self.handle.context().as_raw()) };
    }

    fn ensure_event_thread(self: &Arc<Self>, sched: &mut Sched) -> Result<(), ()> {
        if sched.event_thread.is_some() {
            return Ok(());
        }
        let inner = self.clone();
        let handle = std::thread::Builder::new()
            .name("usb-libusb-events".into())
            .spawn(move || run_event_loop(inner))
            .map_err(|_| ())?;
        sched.event_thread = Some(handle);
        Ok(())
    }

    fn ensure_ctrl_thread(self: &Arc<Self>, sched: &mut Sched) -> Result<(), ()> {
        if sched.ctrl_thread.is_some() {
            return Ok(());
        }
        let inner = self.clone();
        let handle = std::thread::Builder::new()
            .name("usb-libusb-ctrl".into())
            .spawn(move || run_ctrl_loop(inner))
            .map_err(|_| ())?;
        sched.ctrl_thread = Some(handle);
        Ok(())
    }

    fn build_bulk_or_interrupt(
        self: &Arc<Self>,
        mut spec: BulkBuild,
    ) -> Result<Arc<ActiveTransfer>, (i32, Completion)> {
        let Ok(length) = c_int::try_from(spec.buffer.len()) else {
            return Err((wire::EINVAL, spec.done));
        };
        // SAFETY: `0` iso packets allocates a standard transfer structure.
        let raw = unsafe { rusb::ffi::libusb_alloc_transfer(0) };
        if raw.is_null() {
            return Err((wire::EPROTO, spec.done));
        }
        let buf_ptr = if spec.buffer.is_empty() {
            std::ptr::null_mut()
        } else {
            spec.buffer.as_mut_ptr()
        };
        let transfer_type = if spec.kind == TransferType::Interrupt {
            LIBUSB_TRANSFER_TYPE_INTERRUPT
        } else {
            LIBUSB_TRANSFER_TYPE_BULK
        };
        let active = Arc::new(ActiveTransfer {
            raw,
            iso_cap: 0,
            recycle_raw: AtomicBool::new(false),
            gate: Mutex::new(ActiveGate {
                submitted: false,
                cancelled: false,
            }),
            inner: self.clone(),
            seqnum: spec.seqnum,
            lane: Some(spec.lane),
            payload: Mutex::new(Some(ActivePayload {
                buffer: spec.buffer,
                done: spec.done,
                kind: ActivePayloadKind::BulkOrInterrupt {
                    address: spec.address,
                    kind: spec.kind,
                    direction: spec.direction,
                    needs_zlp: spec.needs_zlp,
                    is_zlp_followup: spec.is_zlp_followup,
                    reported_sent: spec.reported_sent,
                },
            })),
        });
        let user_data = Arc::into_raw(active.clone()) as *mut c_void;
        // SAFETY: `raw` is freshly allocated and owned by `active`; `buf_ptr` stays valid inside
        // `active.payload` until `on_transfer_complete` runs; `timeout = 0` avoids OS pipe aborts.
        unsafe {
            (*raw).dev_handle = self.handle.as_raw();
            (*raw).flags = 0;
            (*raw).endpoint = spec.address;
            (*raw).transfer_type = transfer_type;
            (*raw).timeout = 0;
            (*raw).length = length;
            (*raw).buffer = buf_ptr;
            (*raw).num_iso_packets = 0;
            (*raw).callback = on_transfer_complete;
            (*raw).user_data = user_data;
        }
        Ok(active)
    }

    fn build_iso(
        self: &Arc<Self>,
        mut spec: IsoBuild,
    ) -> Result<Arc<ActiveTransfer>, (i32, Completion)> {
        let Ok(length) = c_int::try_from(spec.buffer.len()) else {
            self.put_iso_buffer(spec.buffer);
            return Err((wire::EINVAL, spec.done));
        };
        let count = spec.asked.len();
        let Some((raw, cap_packets)) = self.iso_pools().take_raw(count) else {
            self.put_iso_buffer(spec.buffer);
            return Err((wire::EPROTO, spec.done));
        };
        let buf_ptr = if spec.buffer.is_empty() {
            std::ptr::null_mut()
        } else {
            spec.buffer.as_mut_ptr()
        };
        // SAFETY: `raw` has at least `count` iso descriptors; fill them before moving `spec.asked`
        // into `ActivePayload` to avoid cloning the descriptor vector on every iso URB.
        unsafe {
            let descs = (*raw).iso_packet_desc.as_mut_ptr();
            for (i, packet) in spec.asked.iter().enumerate() {
                let desc = descs.add(i);
                (*desc).length = packet.length;
                (*desc).actual_length = 0;
                (*desc).status = 0;
            }
        }
        let active = Arc::new(ActiveTransfer {
            raw,
            iso_cap: cap_packets,
            recycle_raw: AtomicBool::new(true),
            gate: Mutex::new(ActiveGate {
                submitted: false,
                cancelled: false,
            }),
            inner: self.clone(),
            seqnum: spec.seqnum,
            lane: Some(spec.lane),
            payload: Mutex::new(Some(ActivePayload {
                buffer: spec.buffer,
                done: spec.done,
                kind: ActivePayloadKind::Iso {
                    direction: spec.direction,
                    max_total: spec.max_total,
                    asked: spec.asked,
                },
            })),
        });
        let user_data = Arc::into_raw(active.clone()) as *mut c_void;
        // SAFETY: `raw` has at least `count` iso descriptors and `buffer` remains pinned in
        // `active.payload` until `on_transfer_complete` runs.
        unsafe {
            (*raw).dev_handle = self.handle.as_raw();
            (*raw).flags = 0;
            (*raw).endpoint = spec.address;
            (*raw).transfer_type = LIBUSB_TRANSFER_TYPE_ISOCHRONOUS;
            (*raw).timeout = ISO_TIMEOUT_MS;
            (*raw).status = 0;
            (*raw).actual_length = 0;
            (*raw).length = length;
            (*raw).buffer = buf_ptr;
            (*raw).num_iso_packets = count as c_int;
            (*raw).callback = on_transfer_complete;
            (*raw).user_data = user_data;
        }
        Ok(active)
    }

    fn build_control(
        self: &Arc<Self>,
        transfer: &Transfer,
        done: Completion,
        ctrl_done: Arc<(Mutex<bool>, Condvar)>,
    ) -> Result<Arc<ActiveTransfer>, (i32, Completion)> {
        let setup = &transfer.setup;
        let (request_type, request) = (setup[0], setup[1]);
        let value = u16::from_le_bytes([setup[2], setup[3]]);
        let index = u16::from_le_bytes([setup[4], setup[5]]);
        let setup_len = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        let is_in = request_type & 0x80 != 0;
        let data_len = if is_in {
            setup_len.min(transfer.length as usize)
        } else {
            transfer.data.len()
        };
        let Ok(w_length) = u16::try_from(data_len) else {
            return Err((wire::EINVAL, done));
        };
        let total_len = CONTROL_SETUP_BYTES + data_len;
        if c_int::try_from(total_len).is_err() {
            return Err((wire::EINVAL, done));
        }
        let mut buffer = vec![0u8; total_len];
        if !is_in && !transfer.data.is_empty() {
            buffer[CONTROL_SETUP_BYTES..].copy_from_slice(&transfer.data);
        }
        // SAFETY: `0` iso packets allocates a control transfer structure.
        let raw = unsafe { rusb::ffi::libusb_alloc_transfer(0) };
        if raw.is_null() {
            return Err((wire::EPROTO, done));
        }
        let buf_ptr = buffer.as_mut_ptr();
        let active = Arc::new(ActiveTransfer {
            raw,
            iso_cap: 0,
            recycle_raw: AtomicBool::new(false),
            gate: Mutex::new(ActiveGate {
                submitted: false,
                cancelled: false,
            }),
            inner: self.clone(),
            seqnum: transfer.seqnum,
            lane: None,
            payload: Mutex::new(Some(ActivePayload {
                buffer,
                done,
                kind: ActivePayloadKind::Control { is_in, ctrl_done },
            })),
        });
        let user_data = Arc::into_raw(active.clone()) as *mut c_void;
        // SAFETY: `buffer` has `8 + w_length` bytes and stays pinned inside `active.payload` until
        // `on_transfer_complete` runs.
        unsafe {
            rusb::ffi::libusb_fill_control_setup(buf_ptr, request_type, request, value, index, w_length);
            rusb::ffi::libusb_fill_control_transfer(
                raw,
                self.handle.as_raw(),
                buf_ptr,
                on_transfer_complete,
                user_data,
                CONTROL_TIMEOUT_MS,
            );
        }
        Ok(active)
    }

    fn prepare_pending(
        self: &Arc<Self>,
        job: PendingAsync,
    ) -> Result<Arc<ActiveTransfer>, (i32, Completion)> {
        let seqnum = job.seqnum;
        let lane = job.lane;
        let done = job.done;
        match job.kind {
            PendingKind::BulkOrInterrupt {
                address,
                kind,
                direction,
                buffer,
                needs_zlp,
            } => self.build_bulk_or_interrupt(BulkBuild {
                seqnum,
                lane,
                address,
                kind,
                direction,
                buffer,
                needs_zlp,
                is_zlp_followup: false,
                reported_sent: 0,
                done,
            }),
            PendingKind::Iso {
                address,
                direction,
                max_total,
                asked,
                buffer,
            } => self.build_iso(IsoBuild {
                seqnum,
                lane,
                address,
                direction,
                max_total,
                asked,
                buffer,
                done,
            }),
        }
    }

    fn enqueue_ready_locked(
        self: &Arc<Self>,
        sched: &mut Sched,
        lane_key: (u8, Direction),
        to_submit: &mut Vec<(Arc<ActiveTransfer>, bool)>,
        immediate_failures: &mut Vec<(Completion, i32)>,
    ) {
        loop {
            if sched.closed {
                break;
            }
            let Some(job) = sched.lanes.get_mut(&lane_key).and_then(Lane::pop_ready) else {
                break;
            };
            let is_iso = job.is_iso;
            let seqnum = job.seqnum;
            if sched.in_flight_map.contains_key(&seqnum) {
                immediate_failures.push((job.done, wire::EINVAL));
                continue;
            }
            match self.prepare_pending(job) {
                Ok(active) => {
                    let lane = sched.lanes.entry(lane_key).or_default();
                    lane.active += 1;
                    lane.active_is_iso = is_iso;
                    sched.in_flight += 1;
                    sched.in_flight_map.insert(
                        seqnum,
                        InFlightEntry {
                            lane: Some(lane_key),
                            cancelled: false,
                            abandoned: false,
                            current: active.clone(),
                        },
                    );
                    to_submit.push((active, is_iso));
                }
                Err((status, done)) => immediate_failures.push((done, status)),
            }
        }
    }

    fn submit_batch(self: &Arc<Self>, mut batch: Vec<(Arc<ActiveTransfer>, bool)>, on_event_thread: bool) {
        let mut idx = 0;
        while idx < batch.len() {
            let (active, is_iso) = &batch[idx];
            idx += 1;
            let mut gate = active.gate.lock().unwrap_or_else(PoisonError::into_inner);
            let fail_status = if gate.cancelled {
                Some(wire::ECONNRESET)
            } else {
                // SAFETY: `active.raw` is initialized with `user_data` holding a cloned `Arc`.
                let rc = unsafe { rusb::ffi::libusb_submit_transfer(active.raw) };
                if rc == 0 {
                    gate.submitted = true;
                    None
                } else {
                    if *is_iso
                        && rc == LIBUSB_ERROR_NOT_SUPPORTED
                        && !self.warned_iso.swap(true, Ordering::SeqCst)
                    {
                        eprintln!(
                            "nightjar: USB {}: libusb reported isochronous transfers unsupported on this driver",
                            self.described.busid
                        );
                    }
                    Some(errno(rc))
                }
            };
            drop(gate);
            if let Some(status) = fail_status {
                // Free synchronously failed transfers rather than pooling potentially dirty backend state.
                active.recycle_raw.store(false, Ordering::Release);
                // Callback will not run for a transfer that failed before/at submission, so
                // reclaim the callback `Arc` refcount now.
                // SAFETY: `(*active.raw).user_data` was created with `Arc::into_raw` and never taken.
                unsafe {
                    let user_data = (*active.raw).user_data;
                    if !user_data.is_null() {
                        drop(Arc::from_raw(user_data as *const ActiveTransfer));
                    }
                }
                let payload = active
                    .payload
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                let mut ctrl_done_signal = None;
                let mut done_completion = None;
                if let Some(payload) = payload {
                    done_completion = Some(payload.done);
                    match payload.kind {
                        ActivePayloadKind::Control { ctrl_done, .. } => {
                            ctrl_done_signal = Some(ctrl_done);
                        }
                        ActivePayloadKind::Iso { .. } => {
                            self.put_iso_buffer(payload.buffer);
                        }
                        ActivePayloadKind::BulkOrInterrupt { .. } => {}
                    }
                }
                let retired = self.retire_transfer(active.seqnum);
                if retired.emptied && !on_event_thread {
                    self.interrupt_events();
                }
                if let Some(done) = done_completion {
                    done.complete(Reply::failed(status));
                }
                if let Some(ctrl_done) = ctrl_done_signal {
                    let (lock, cvar) = &*ctrl_done;
                    *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
                    cvar.notify_all();
                }
                for (done, err) in retired.next_failures {
                    done.complete(Reply::failed(err));
                }
                batch.extend(retired.next_batch);
            }
        }
    }

    fn retire_transfer(self: &Arc<Self>, seqnum: u32) -> RetireOutcome {
        let mut to_submit = Vec::new();
        let mut immediate_failures = Vec::new();
        let mut emptied = false;
        let mut sched = self.sched();
        if let Some(entry) = sched.in_flight_map.remove(&seqnum) {
            sched.in_flight = sched.in_flight.saturating_sub(1);
            emptied = sched.in_flight == 0;
            if let Some(lane_key) = entry.lane {
                if let Some(lane) = sched.lanes.get_mut(&lane_key) {
                    lane.active = lane.active.saturating_sub(1);
                    if entry.abandoned {
                        lane.abandoned = lane.abandoned.saturating_sub(1);
                    }
                }
                self.enqueue_ready_locked(&mut sched, lane_key, &mut to_submit, &mut immediate_failures);
            }
            self.unlink_wake.notify_all();
        }
        if !to_submit.is_empty() {
            emptied = false;
            self.event_wake.notify_all();
        }
        RetireOutcome {
            next_batch: to_submit,
            next_failures: immediate_failures,
            emptied,
        }
    }

    fn control_standard(&self, transfer: &Transfer) -> Option<Reply> {
        let setup = &transfer.setup;
        let done = |result: rusb::Result<()>| result.map_or_else(|e| Reply::failed(rusb_errno(e)), |()| Reply::sent(0));
        let busid = &self.described.busid;
        match standard(setup)? {
            Standard::SetConfiguration(value) => {
                let mut state = self.state();
                let prev = state.inner.configuration;
                let reply = set_configuration(&self.handle, &mut state.inner, value, busid);
                // Losing the interfaces also retires their alternate settings.
                if state.inner.configuration != prev {
                    state.active_alts.clear();
                }
                Some(reply)
            }
            Standard::PortReset => {
                let mut state = self.state();
                let reply = reset_port(&self.handle, &mut state.inner, busid);
                if reply.status == 0 {
                    state.active_alts.clear();
                    let cfg = state.inner.configuration;
                    if let Some(alt_config) = state.alt_configs.get(&cfg) {
                        state.inner.endpoints = alt_config.initial_endpoints();
                    }
                }
                Some(reply)
            }
            Standard::SetInterface { interface, setting } => {
                Some(set_interface(&self.handle, &mut self.state(), interface, setting))
            }
            Standard::ClearHalt(endpoint) => Some(done(self.handle.clear_halt(endpoint))),
        }
    }

    fn let_go(&self) {
        let mut state = self.state();
        close_state(&self.handle, &mut state.inner, &self.described.busid);
        state.kept = None;
    }

    fn close_inner(self: &Arc<Self>) {
        self.closed.store(true, Ordering::SeqCst);
        let (queued_ctrl, queued_lanes, active_transfers, event_thread, ctrl_thread, already_closed) = {
            let mut sched = self.sched();
            let already_closed = std::mem::replace(&mut sched.closed, true);
            sched.stop_events = true;
            let queued_ctrl: Vec<CtrlJob> = sched.ctrl_queue.drain(..).collect();
            let queued_lanes: Vec<PendingAsync> = sched
                .lanes
                .values_mut()
                .flat_map(|lane| lane.queued.drain(..))
                .collect();
            let mut active_transfers = Vec::with_capacity(sched.in_flight_map.len());
            for entry in sched.in_flight_map.values_mut() {
                entry.cancelled = true;
                active_transfers.push(entry.current.clone());
            }
            (
                queued_ctrl,
                queued_lanes,
                active_transfers,
                sched.event_thread.take(),
                sched.ctrl_thread.take(),
                already_closed,
            )
        };
        if already_closed {
            return;
        }
        self.ctrl_wake.notify_all();
        self.event_wake.notify_all();
        self.unlink_wake.notify_all();
        drop(queued_ctrl);
        drop(queued_lanes);

        for active in active_transfers {
            let mut gate = active.gate.lock().unwrap_or_else(PoisonError::into_inner);
            gate.cancelled = true;
            if gate.submitted {
                // SAFETY: `active.raw` stays allocated until `active` drops.
                let _ = unsafe { rusb::ffi::libusb_cancel_transfer(active.raw) };
            }
        }
        self.interrupt_events();

        let current = std::thread::current().id();
        let threads: Vec<_> = [event_thread, ctrl_thread]
            .into_iter()
            .flatten()
            .filter(|t| t.thread().id() != current)
            .collect();

        if threads.is_empty() && self.sched().in_flight == 0 && self.sched().ctrl_active.is_none() {
            self.let_go();
            return;
        }

        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let waiter_done = done.clone();
        let waiter_inner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("usb close waiter".into())
            .spawn(move || {
                {
                    let mut sched = waiter_inner.sched();
                    while sched.in_flight > 0 || sched.ctrl_active.is_some() {
                        sched = waiter_inner
                            .unlink_wake
                            .wait(sched)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                }
                waiter_inner.interrupt_events();
                for thread in threads {
                    let _ = thread.join();
                }
                waiter_inner.let_go();
                let (lock, cvar) = &*waiter_done;
                *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
                cvar.notify_all();
            });
        match spawned {
            Ok(_) => {
                let (lock, cvar) = &*done;
                let mut finished = lock.lock().unwrap_or_else(PoisonError::into_inner);
                let deadline = Instant::now() + ABANDON_AFTER;
                while !*finished {
                    let now = Instant::now();
                    if now >= deadline {
                        eprintln!(
                            "nightjar: usb close gave up waiting after {} s: transfers are left to finish detached; interfaces release once they end",
                            ABANDON_AFTER.as_secs()
                        );
                        break;
                    }
                    let (guard, _) = cvar
                        .wait_timeout(finished, deadline - now)
                        .unwrap_or_else(|poison| poison.into_inner());
                    finished = guard;
                }
            }
            Err(error) => {
                eprintln!("nightjar: usb close could not start its waiter thread ({error})");
                self.let_go();
            }
        }
    }
}

extern "system" fn on_transfer_complete(raw: *mut rusb::ffi::libusb_transfer) {
    // SAFETY: `user_data` was produced by `Arc::into_raw` in `build_*` and belongs exclusively to
    // this single callback invocation.
    let active = unsafe {
        if raw.is_null() || (*raw).user_data.is_null() {
            return;
        }
        Arc::from_raw((*raw).user_data as *const ActiveTransfer)
    };
    let Some(payload) = active
        .payload
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };

    let (status, actual_length) = unsafe {
        (
            (*raw).status,
            usize::try_from((*raw).actual_length).unwrap_or(0),
        )
    };

    let entry_cancelled = {
        let sched = active.inner.sched();
        sched.closed
            || sched
                .in_flight_map
                .get(&active.seqnum)
                .is_some_and(|e| e.cancelled)
    };

    match payload.kind {
        ActivePayloadKind::BulkOrInterrupt {
            address,
            kind,
            direction,
            needs_zlp,
            is_zlp_followup,
            reported_sent,
        } => {
            match complete_bulk_or_interrupt(BulkStep {
                direction,
                status,
                actual_length,
                buffer: payload.buffer,
                cancelled: entry_cancelled,
                needs_zlp,
                is_zlp_followup,
                reported_sent,
            }) {
                AsyncStep::SubmitZlp { reported_sent } => {
                    let lane_key = active.lane.expect("bulk/interrupt has lane");
                    let zlp_active = active.inner.build_bulk_or_interrupt(BulkBuild {
                        seqnum: active.seqnum,
                        lane: lane_key,
                        address,
                        kind,
                        direction: Direction::Out,
                        buffer: Vec::new(),
                        needs_zlp: false,
                        is_zlp_followup: true,
                        reported_sent,
                        done: payload.done,
                    });
                    match zlp_active {
                        Ok(zlp) => {
                            let swapped = {
                                let mut sched = active.inner.sched();
                                let closed = sched.closed;
                                if let Some(entry) = sched.in_flight_map.get_mut(&active.seqnum)
                                    && !entry.cancelled
                                    && !closed
                                {
                                    entry.current = zlp.clone();
                                    true
                                } else {
                                    false
                                }
                            };
                            if swapped {
                                active.inner.submit_batch(vec![(zlp, false)], true);
                                return;
                            }
                            // Cancelled before ZLP could be registered; reclaim `zlp`'s callback Arc.
                            unsafe {
                                let user_data = (*zlp.raw).user_data;
                                if !user_data.is_null() {
                                    drop(Arc::from_raw(user_data as *const ActiveTransfer));
                                }
                            }
                            let zlp_payload = zlp
                                .payload
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .take();
                            let retired = active.inner.retire_transfer(active.seqnum);
                            if let Some(p) = zlp_payload {
                                p.done.complete(Reply::failed(wire::ECONNRESET));
                            }
                            for (d, err) in retired.next_failures {
                                d.complete(Reply::failed(err));
                            }
                            active.inner.submit_batch(retired.next_batch, true);
                        }
                        Err((err, done)) => {
                            let retired = active.inner.retire_transfer(active.seqnum);
                            done.complete(Reply::failed(err));
                            for (d, e) in retired.next_failures {
                                d.complete(Reply::failed(e));
                            }
                            active.inner.submit_batch(retired.next_batch, true);
                        }
                    }
                }
                AsyncStep::Done(reply) => {
                    let retired = active.inner.retire_transfer(active.seqnum);
                    payload.done.complete(reply);
                    for (d, e) in retired.next_failures {
                        d.complete(Reply::failed(e));
                    }
                    active.inner.submit_batch(retired.next_batch, true);
                }
            }
        }
        ActivePayloadKind::Iso {
            direction,
            max_total,
            asked,
        } => {
            let reply = if entry_cancelled {
                Reply::failed(wire::ECONNRESET)
            } else if status != LIBUSB_TRANSFER_COMPLETED {
                Reply::failed(libusb_transfer_status(status))
            } else {
                let mut completed = active.inner.iso_pools().take_completed(asked.len());
                // SAFETY: `raw` is an iso transfer with `asked.len()` descriptors and libusb finished.
                unsafe {
                    let descs = (*raw).iso_packet_desc.as_ptr();
                    let mut offset = 0usize;
                    for (i, packet) in asked.iter().enumerate() {
                        let desc = &*descs.add(i);
                        completed.push(CompletedPacket {
                            offset,
                            actual_length: desc.actual_length,
                            status: libusb_transfer_status(desc.status),
                        });
                        offset += packet.length as usize;
                    }
                }
                let packed = pack_iso_reply(direction, max_total, &asked, &completed, &payload.buffer);
                active.inner.iso_pools().put_completed(completed);
                packed
            };
            active.inner.put_iso_buffer(payload.buffer);
            let retired = active.inner.retire_transfer(active.seqnum);
            payload.done.complete(reply);
            for (d, e) in retired.next_failures {
                d.complete(Reply::failed(e));
            }
            active.inner.submit_batch(retired.next_batch, true);
        }
        ActivePayloadKind::Control { is_in, ctrl_done } => {
            let reply = complete_control_transfer(is_in, status, actual_length, payload.buffer, entry_cancelled);
            let retired = active.inner.retire_transfer(active.seqnum);
            payload.done.complete(reply);
            let (lock, cvar) = &*ctrl_done;
            *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
            cvar.notify_all();
            for (d, e) in retired.next_failures {
                d.complete(Reply::failed(e));
            }
            active.inner.submit_batch(retired.next_batch, true);
        }
    }
}

fn run_event_loop(inner: Arc<Inner>) {
    loop {
        {
            let mut sched = inner.sched();
            while sched.in_flight == 0 && !sched.stop_events {
                sched = inner
                    .event_wake
                    .wait(sched)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if sched.stop_events && sched.in_flight == 0 {
                return;
            }
        }
        let mut completed = 0 as c_int;
        // SAFETY: `inner.handle` keeps the context alive; only this thread runs `handle_events`.
        let rc = unsafe {
            rusb::ffi::libusb_handle_events_completed(inner.handle.context().as_raw(), &mut completed)
        };
        if rc < 0 {
            let sched = inner.sched();
            if sched.stop_events && sched.in_flight == 0 {
                return;
            }
            drop(sched);
            if rc != LIBUSB_ERROR_INTERRUPTED {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

fn run_ctrl_loop(inner: Arc<Inner>) {
    loop {
        let job = {
            let mut sched = inner.sched();
            loop {
                if sched.closed {
                    return;
                }
                if sched.ctrl_abandoned > 0 {
                    sched = inner
                        .ctrl_wake
                        .wait(sched)
                        .unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                if let Some(job) = sched.ctrl_queue.pop_front() {
                    sched.ctrl_active = Some(job.transfer.seqnum);
                    break job;
                }
                sched = inner
                    .ctrl_wake
                    .wait(sched)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let seqnum = job.transfer.seqnum;
        if let Some(reply) = inner.control_standard(&job.transfer) {
            job.done.complete(reply);
        } else {
            let ctrl_done = Arc::new((Mutex::new(false), Condvar::new()));
            match inner.build_control(&job.transfer, job.done, ctrl_done.clone()) {
                Ok(active) => {
                    let registered = {
                        let mut sched = inner.sched();
                        if sched.closed
                            || sched.in_flight_map.contains_key(&seqnum)
                            || inner.ensure_event_thread(&mut sched).is_err()
                        {
                            false
                        } else {
                            sched.in_flight += 1;
                            sched.in_flight_map.insert(
                                seqnum,
                                InFlightEntry {
                                    lane: None,
                                    cancelled: false,
                                    abandoned: false,
                                    current: active.clone(),
                                },
                            );
                            inner.event_wake.notify_all();
                            true
                        }
                    };
                    if registered {
                        inner.submit_batch(vec![(active, false)], false);
                        inner.interrupt_events();
                        let (lock, cvar) = &*ctrl_done;
                        let mut finished = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        while !*finished {
                            finished = cvar.wait(finished).unwrap_or_else(PoisonError::into_inner);
                        }
                    } else {
                        unsafe {
                            let user_data = (*active.raw).user_data;
                            if !user_data.is_null() {
                                drop(Arc::from_raw(user_data as *const ActiveTransfer));
                            }
                        }
                        if let Some(p) = active
                            .payload
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take()
                        {
                            p.done.complete(Reply::failed(wire::ESHUTDOWN));
                        }
                    }
                }
                Err((status, done)) => done.complete(Reply::failed(status)),
            }
        }
        let mut sched = inner.sched();
        if sched.ctrl_active == Some(seqnum) {
            sched.ctrl_active = None;
        } else if sched.ctrl_abandoned > 0 {
            sched.ctrl_abandoned -= 1;
        }
        inner.unlink_wake.notify_all();
        inner.ctrl_wake.notify_all();
    }
}

impl Drop for Libusb {
    /// Releases all claimed interfaces before `self.handle` drops (`libusb_close`), so Linux's
    /// auto-detached kernel drivers reattach even when dropped without an explicit `close()`.
    fn drop(&mut self) {
        self.inner.close_inner();
    }
}

fn validate_submit_bounds(transfer: &Transfer) -> Result<(), i32> {
    if transfer.length > wire::MAX_TRANSFER {
        return Err(wire::EINVAL);
    }
    if !transfer.is_control() && transfer.endpoint > 0x0f {
        return Err(wire::EINVAL);
    }
    Ok(())
}

impl UsbDevice for Libusb {
    fn describe(&self) -> wire::Device {
        wire::Device {
            configuration: self.inner.state().inner.configuration,
            ..self.inner.described.clone()
        }
    }

    fn class(&self) -> u8 {
        self.inner.class
    }

    fn submit(&self, transfer: Transfer, done: Completion) {
        if self.inner.closed.load(Ordering::Acquire) {
            return done.complete(Reply::failed(wire::ESHUTDOWN));
        }
        if let Err(status) = validate_submit_bounds(&transfer) {
            return done.complete(Reply::failed(status));
        }
        if transfer.is_control() {
            let mut sched = self.inner.sched();
            if sched.closed {
                drop(sched);
                return done.complete(Reply::failed(wire::ESHUTDOWN));
            }
            if sched.in_flight_map.contains_key(&transfer.seqnum)
                || sched.ctrl_active == Some(transfer.seqnum)
            {
                drop(sched);
                return done.complete(Reply::failed(wire::EINVAL));
            }
            if self.inner.ensure_ctrl_thread(&mut sched).is_err() {
                drop(sched);
                return done.complete(Reply::failed(wire::EPROTO));
            }
            sched.ctrl_queue.push_back(CtrlJob { transfer, done });
            drop(sched);
            self.inner.ctrl_wake.notify_all();
            return;
        }
        let address = transfer.endpoint | if transfer.direction == Direction::In { 0x80 } else { 0 };
        let endpoint_info = self.inner.state().inner.endpoints.get(&address).copied();
        let Some((kind, max_packet)) = endpoint_info else {
            return done.complete(Reply::failed(wire::EPIPE));
        };
        let lane_key = (transfer.endpoint, transfer.direction);
        let pending = if transfer.is_isochronous() {
            let total = match iso_plan(&transfer) {
                Ok(total) => total,
                Err(status) => return done.complete(Reply::failed(status)),
            };
            let buffer = self.inner.take_iso_buffer(&transfer, total);
            PendingAsync {
                seqnum: transfer.seqnum,
                lane: lane_key,
                is_iso: true,
                done,
                kind: PendingKind::Iso {
                    address,
                    direction: transfer.direction,
                    max_total: transfer.length,
                    asked: transfer.iso,
                    buffer,
                },
            }
        } else {
            let (buffer, needs_zlp) = match transfer.direction {
                Direction::In => (vec![0u8; transfer.length as usize], false),
                Direction::Out => {
                    let zlp = should_add_zero_packet(transfer.flags, transfer.data.len(), max_packet);
                    (transfer.data, zlp)
                }
            };
            PendingAsync {
                seqnum: transfer.seqnum,
                lane: lane_key,
                is_iso: false,
                done,
                kind: PendingKind::BulkOrInterrupt {
                    address,
                    kind,
                    direction: transfer.direction,
                    buffer,
                    needs_zlp,
                },
            }
        };

        let mut to_submit = Vec::new();
        let mut immediate_failures = Vec::new();
        {
            let mut sched = self.inner.sched();
            if sched.closed {
                drop(sched);
                return pending.done.complete(Reply::failed(wire::ESHUTDOWN));
            }
            if sched.in_flight_map.contains_key(&pending.seqnum) {
                drop(sched);
                return pending.done.complete(Reply::failed(wire::EINVAL));
            }
            if self.inner.ensure_event_thread(&mut sched).is_err() {
                drop(sched);
                return pending.done.complete(Reply::failed(wire::EPROTO));
            }
            let lane = sched.lanes.entry(lane_key).or_default();
            if let Some(ready) = lane.push_or_ready(pending) {
                let is_iso = ready.is_iso;
                let seqnum = ready.seqnum;
                match self.inner.prepare_pending(ready) {
                    Ok(active) => {
                        let lane = sched.lanes.entry(lane_key).or_default();
                        lane.active += 1;
                        lane.active_is_iso = is_iso;
                        sched.in_flight += 1;
                        sched.in_flight_map.insert(
                            seqnum,
                            InFlightEntry {
                                lane: Some(lane_key),
                                cancelled: false,
                                abandoned: false,
                                current: active.clone(),
                            },
                        );
                        to_submit.push((active, is_iso));
                        self.inner.event_wake.notify_all();
                    }
                    Err((status, done)) => immediate_failures.push((done, status)),
                }
            }
        }
        for (done, status) in immediate_failures {
            done.complete(Reply::failed(status));
        }
        self.inner.submit_batch(to_submit, false);
    }

    fn unlink(&self, seqnum: u32) {
        let mut dropped_ctrl: Option<CtrlJob> = None;
        let mut dropped_async: Option<PendingAsync> = None;
        let mut cancel_target: Option<Arc<ActiveTransfer>> = None;
        let mut watch_ctrl_sync = false;
        {
            let mut sched = self.inner.sched();
            if let Some(pos) = sched
                .ctrl_queue
                .iter()
                .position(|job| job.transfer.seqnum == seqnum)
            {
                dropped_ctrl = sched.ctrl_queue.remove(pos);
            } else {
                for lane in sched.lanes.values_mut() {
                    if let Some(pos) = lane.queued.iter().position(|job| job.seqnum == seqnum) {
                        dropped_async = lane.queued.remove(pos);
                        break;
                    }
                }
                if dropped_async.is_none() {
                    if let Some(entry) = sched.in_flight_map.get_mut(&seqnum) {
                        entry.cancelled = true;
                        cancel_target = Some(entry.current.clone());
                    } else if sched.ctrl_active == Some(seqnum) {
                        watch_ctrl_sync = true;
                    }
                }
            }
        }
        drop(dropped_ctrl);
        drop(dropped_async);

        if let Some(active) = cancel_target {
            {
                let mut gate = active.gate.lock().unwrap_or_else(PoisonError::into_inner);
                gate.cancelled = true;
                if gate.submitted {
                    // SAFETY: `active.raw` stays valid while `active` is alive.
                    let _ = unsafe { rusb::ffi::libusb_cancel_transfer(active.raw) };
                }
            }
            let mut sched = self.inner.sched();
            let deadline = Instant::now() + ABANDON_AFTER;
            while sched.in_flight_map.contains_key(&seqnum) {
                let now = Instant::now();
                if now >= deadline {
                    if let Some(entry) = sched.in_flight_map.get_mut(&seqnum)
                        && !entry.abandoned
                    {
                        entry.abandoned = true;
                        if let Some(lane_key) = entry.lane
                            && let Some(lane) = sched.lanes.get_mut(&lane_key)
                        {
                            lane.abandoned += 1;
                        }
                    }
                    eprintln!(
                        "nightjar: usb unlink of seqnum {seqnum} gave up after {} s: transfer stays detached until its callback finishes",
                        ABANDON_AFTER.as_secs()
                    );
                    return;
                }
                let (guard, _) = self
                    .inner
                    .unlink_wake
                    .wait_timeout(sched, deadline - now)
                    .unwrap_or_else(|poison| poison.into_inner());
                sched = guard;
            }
        } else if watch_ctrl_sync {
            let mut sched = self.inner.sched();
            let deadline = Instant::now() + ABANDON_AFTER;
            while sched.ctrl_active == Some(seqnum) {
                let now = Instant::now();
                if now >= deadline {
                    sched.ctrl_active = None;
                    sched.ctrl_abandoned += 1;
                    eprintln!(
                        "nightjar: usb unlink of control seqnum {seqnum} gave up after {} s",
                        ABANDON_AFTER.as_secs()
                    );
                    return;
                }
                let (guard, _) = self
                    .inner
                    .unlink_wake
                    .wait_timeout(sched, deadline - now)
                    .unwrap_or_else(|poison| poison.into_inner());
                sched = guard;
            }
        }
    }

    fn close(&self) {
        self.inner.close_inner();
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use rusb::constants::{LIBUSB_TRANSFER_ERROR, LIBUSB_TRANSFER_NO_DEVICE, LIBUSB_TRANSFER_STALL};

    struct FakeAltHandle {
        result: rusb::Result<()>,
    }

    impl SetInterface for FakeAltHandle {
        fn set_alternate_setting(&self, _interface: u8, _setting: u8) -> rusb::Result<()> {
            self.result
        }
    }

    #[derive(Default)]
    struct ReleaseLog(std::cell::RefCell<Vec<u8>>, std::cell::RefCell<Vec<(u8, usize)>>);

    impl Configure for ReleaseLog {
        fn claim_interface(&self, _interface: u8) -> rusb::Result<()> { Ok(()) }
        fn release_interface(&self, interface: u8) -> rusb::Result<()> { self.0.borrow_mut().push(interface); Ok(()) }
        fn set_auto_detach_kernel_driver(&self, _on: bool) -> rusb::Result<()> { Ok(()) }
        fn attach_kernel_driver(&self, interface: u8) -> rusb::Result<()> { self.1.borrow_mut().push((interface, self.0.borrow().len())); Err(rusb::Error::Busy) }
        fn set_active_configuration(&self, _value: u8) -> rusb::Result<()> { Ok(()) }
        fn reset(&self) -> rusb::Result<()> { Ok(()) }
    }

    #[test]
    fn async_bulk_and_interrupt_completion_and_zlp_transitions() {
        assert!(should_add_zero_packet(URB_ZERO_PACKET, 64, 64));
        assert!(!should_add_zero_packet(URB_ZERO_PACKET, 63, 64));
        assert!(!should_add_zero_packet(URB_ZERO_PACKET, 0, 64));
        assert!(!should_add_zero_packet(0, 64, 64));

        // IN short read truncates to actual_length without timeout slicing.
        let mut buf = vec![0u8; 512];
        buf[..7].copy_from_slice(b"gamepad");
        assert_eq!(
            complete_bulk_or_interrupt(BulkStep {
                direction: Direction::In,
                status: LIBUSB_TRANSFER_COMPLETED,
                actual_length: 7,
                buffer: buf,
                cancelled: false,
                needs_zlp: false,
                is_zlp_followup: false,
                reported_sent: 0,
            }),
            AsyncStep::Done(Reply::read(b"gamepad".to_vec()))
        );

        // Cancelled transfer always yields ECONNRESET even if status was LIBUSB_TRANSFER_ERROR.
        assert_eq!(
            complete_bulk_or_interrupt(BulkStep {
                direction: Direction::In,
                status: LIBUSB_TRANSFER_ERROR,
                actual_length: 0,
                buffer: vec![0u8; 64],
                cancelled: true,
                needs_zlp: false,
                is_zlp_followup: false,
                reported_sent: 0,
            }),
            AsyncStep::Done(Reply::failed(wire::ECONNRESET))
        );

        // Stall & disconnect map cleanly.
        assert_eq!(
            complete_bulk_or_interrupt(BulkStep {
                direction: Direction::In,
                status: LIBUSB_TRANSFER_STALL,
                actual_length: 0,
                buffer: vec![0u8; 8],
                cancelled: false,
                needs_zlp: false,
                is_zlp_followup: false,
                reported_sent: 0,
            }),
            AsyncStep::Done(Reply::failed(wire::EPIPE))
        );
        assert_eq!(
            complete_bulk_or_interrupt(BulkStep {
                direction: Direction::Out,
                status: LIBUSB_TRANSFER_NO_DEVICE,
                actual_length: 0,
                buffer: vec![1; 8],
                cancelled: false,
                needs_zlp: false,
                is_zlp_followup: false,
                reported_sent: 0,
            }),
            AsyncStep::Done(Reply::failed(wire::ENODEV))
        );

        // OUT with URB_ZERO_PACKET transitions to SubmitZlp then completes with original byte count.
        let step1 = complete_bulk_or_interrupt(BulkStep {
            direction: Direction::Out,
            status: LIBUSB_TRANSFER_COMPLETED,
            actual_length: 64,
            buffer: vec![7u8; 64],
            cancelled: false,
            needs_zlp: true,
            is_zlp_followup: false,
            reported_sent: 0,
        });
        assert_eq!(step1, AsyncStep::SubmitZlp { reported_sent: 64 });
        let step2 = complete_bulk_or_interrupt(BulkStep {
            direction: Direction::Out,
            status: LIBUSB_TRANSFER_COMPLETED,
            actual_length: 0,
            buffer: Vec::new(),
            cancelled: false,
            needs_zlp: false,
            is_zlp_followup: true,
            reported_sent: 64,
        });
        assert_eq!(step2, AsyncStep::Done(Reply::sent(64)));

        // Control IN strips the 8-byte setup prefix; control OUT reports payload bytes sent.
        let mut ctrl_in = vec![0xAAu8; CONTROL_SETUP_BYTES + 16];
        ctrl_in[CONTROL_SETUP_BYTES..CONTROL_SETUP_BYTES + 4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            complete_control_transfer(true, LIBUSB_TRANSFER_COMPLETED, 4, ctrl_in, false),
            Reply::read(vec![1, 2, 3, 4])
        );
        assert_eq!(
            complete_control_transfer(false, LIBUSB_TRANSFER_COMPLETED, 12, vec![0; CONTROL_SETUP_BYTES + 12], false),
            Reply::sent(12)
        );
    }

    #[test]
    fn lane_scheduler_serializes_bulk_pipelines_iso_and_respects_abandoned_count() {
        let mut lane = Lane::default();
        assert!(lane.can_start(false));
        assert!(lane.can_start(true));

        // One active non-iso transfer blocks both subsequent non-iso and iso transfers until retired.
        lane.active = 1;
        lane.active_is_iso = false;
        assert!(!lane.can_start(false));
        assert!(!lane.can_start(true));

        // Iso transfers pipeline up to MAX_ISO_IN_FLIGHT.
        lane.active_is_iso = true;
        lane.active = MAX_ISO_IN_FLIGHT - 1;
        assert!(lane.can_start(true));
        assert!(!lane.can_start(false));
        lane.active = MAX_ISO_IN_FLIGHT;
        assert!(!lane.can_start(true));

        // Any abandoned transfer holds the lane until its callback completes.
        lane.active = 0;
        lane.abandoned = 1;
        assert!(!lane.can_start(false));
        assert!(!lane.can_start(true));
        lane.abandoned = 0;
        assert!(lane.can_start(false));
    }

    #[test]
    fn multi_alt_setting_initializes_from_alt_0_and_refreshes_on_set_interface() {
        let mut alt = AltConfig::default();
        // Interface 0: alt 0 has EP 0x81 Interrupt(8); alt 1 changes EP 0x81 to Bulk(512) and adds EP 0x02 Bulk(512).
        alt.add_setting(0, 0, [(0x81, (TransferType::Interrupt, 8))]);
        alt.add_setting(0, 1, [(0x81, (TransferType::Bulk, 512)), (0x02, (TransferType::Bulk, 512))]);
        // Interface 1: alt 0 has no endpoints (zero-bandwidth), alt 1 adds EP 0x83 Interrupt(64).
        alt.add_setting(1, 0, []);
        alt.add_setting(1, 1, [(0x83, (TransferType::Interrupt, 64))]);

        let initial = alt.initial_endpoints();
        assert_eq!(initial.get(&0x81), Some(&(TransferType::Interrupt, 8)), "alt 1 must not overwrite alt 0");
        assert!(!initial.contains_key(&0x02));
        assert!(!initial.contains_key(&0x83));

        let config = Config { interfaces: vec![0, 1], endpoints: initial.clone() };
        let mut dev = DeviceState {
            inner: State {
                configuration: 1,
                active: 1,
                claimed: vec![0, 1],
                endpoints: initial,
                configs: HashMap::from([(1, config)]),
                closed: false,
            },
            alt_configs: HashMap::from([(1, alt)]),
            active_alts: HashMap::new(),
            kept: None,
        };

        // Switch interface 0 to alt 1: EP 0x81 becomes Bulk(512) and EP 0x02 appears.
        let ok = FakeAltHandle { result: Ok(()) };
        assert_eq!(set_interface(&ok, &mut dev, 0, 1).status, 0);
        assert_eq!(dev.inner.endpoints.get(&0x81), Some(&(TransferType::Bulk, 512)));
        assert_eq!(dev.inner.endpoints.get(&0x02), Some(&(TransferType::Bulk, 512)));
        assert!(!dev.inner.endpoints.contains_key(&0x83));

        // Switch interface 1 to alt 1: EP 0x83 appears while interface 0 stays on alt 1.
        assert_eq!(set_interface(&ok, &mut dev, 1, 1).status, 0);
        assert_eq!(dev.inner.endpoints.get(&0x81), Some(&(TransferType::Bulk, 512)));
        assert_eq!(dev.inner.endpoints.get(&0x83), Some(&(TransferType::Interrupt, 64)));

        // Failed SetInterface must leave active endpoints unchanged.
        let fail = FakeAltHandle { result: Err(rusb::Error::Pipe) };
        assert_eq!(set_interface(&fail, &mut dev, 0, 0).status, wire::EPIPE);
        assert_eq!(dev.inner.endpoints.get(&0x81), Some(&(TransferType::Bulk, 512)));

        // Switching interface 0 back to alt 0 restores Interrupt(8) and drops EP 0x02.
        assert_eq!(set_interface(&ok, &mut dev, 0, 0).status, 0);
        assert_eq!(dev.inner.endpoints.get(&0x81), Some(&(TransferType::Interrupt, 8)));
        assert!(!dev.inner.endpoints.contains_key(&0x02));
        assert_eq!(dev.inner.endpoints.get(&0x83), Some(&(TransferType::Interrupt, 64)));
    }

    #[test]
    fn active_descriptor_survives_failed_indexed_read_on_reset_and_reconfigure() {
        let mut alt = AltConfig::default();
        alt.add_setting(2, 0, [(0x81, (TransferType::Interrupt, 64))]);
        alt.add_setting(4, 0, []);
        let mut state = DeviceState::new(1, &[2, 4], alt, HashMap::new(), HashMap::new()).inner;
        let handle = ReleaseLog::default();
        claim(&handle, &mut state, &[2, 4]).unwrap();
        assert_eq!(reset_port(&handle, &mut state, "1-2").status, 0);
        assert_eq!(state.claimed, [2, 4]);
        assert_eq!(set_configuration(&handle, &mut state, 0, "1-2").status, 0);
        assert_eq!(set_configuration(&handle, &mut state, 1, "1-2").status, 0);
        assert_eq!(state.endpoints[&0x81], (TransferType::Interrupt, 64));
        close_state(&handle, &mut state, "1-2");
        assert_eq!(*handle.0.borrow(), [2, 4]);
    }

    #[test]
    fn close_state_releases_claimed_interfaces_once_for_close_and_drop() {
        let log = ReleaseLog::default();
        let mut state = State {
            configuration: 1,
            active: 1,
            claimed: vec![0, 1, 2],
            endpoints: HashMap::new(),
            configs: HashMap::new(),
            closed: false,
        };
        close_state(&log, &mut state, "1-2");
        assert!(state.closed);
        assert!(state.claimed.is_empty());
        assert_eq!(*log.0.borrow(), [0, 1, 2]);
        // Second call (e.g. Drop after close()) must be a no-op.
        close_state(&log, &mut state, "1-2");
        assert_eq!(*log.0.borrow(), [0, 1, 2]);
        // A driver that works with several interfaces finds all three free.
        #[cfg(target_os = "linux")]
        assert_eq!(*log.1.borrow(), [(0, 3), (1, 3), (2, 3)]);
    }

    #[test]
    fn validate_submit_bounds_rejects_oversized_length_and_direction_bit_endpoint() {
        let mut transfer = Transfer {
            seqnum: 1,
            endpoint: 1,
            direction: Direction::In,
            flags: 0,
            length: wire::MAX_TRANSFER,
            start_frame: 0,
            interval: 0,
            setup: [0; 8],
            data: Vec::new(),
            iso: Vec::new(),
        };
        assert_eq!(validate_submit_bounds(&transfer), Ok(()));

        transfer.length = wire::MAX_TRANSFER + 1;
        assert_eq!(validate_submit_bounds(&transfer), Err(wire::EINVAL));

        transfer.length = 64;
        transfer.endpoint = 0x81;
        assert_eq!(validate_submit_bounds(&transfer), Err(wire::EINVAL));

        // Control endpoint 0 is valid at wire max length.
        transfer.endpoint = 0;
        assert_eq!(validate_submit_bounds(&transfer), Ok(()));
    }
}
