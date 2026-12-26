//! A device under Linux's usbfs, the stack below Android's `UsbDeviceConnection`: every
//! transfer is a URB on the device's file descriptor, so all endpoints run at once and
//! isochronous ones work, which Java's `UsbRequest` cannot do. Submits return at once; one
//! thread per device waits for completions (`poll`), reaps them and answers the host.
//!
//! The ioctls sit behind [`Kernel`]: [`linux::Usbfs`] on Android and Linux, a fake kernel in
//! the tests, so everything above them runs on any host.
//!
//! The host's driver configures the device as if it were plugged in there. Most of that goes
//! to the device as it is; four standard requests change state the kernel keeps and go
//! through their ioctls instead, as Linux's own USB/IP host does: SET_CONFIGURATION,
//! SET_INTERFACE, CLEAR_FEATURE(ENDPOINT_HALT) and a port reset.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rubylight_protocol::usbip::{self as wire, IsoPacket};

use super::server::{Completion, Direction, Reply, Transfer, UsbDevice};

// Only the Linux backend uses it outside its test.
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
mod abi;
mod descriptors;
mod kernel;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod linux;

pub use descriptors::{
    Configuration, Descriptors, Interface, bus_and_device, parse_sysfs_configuration,
    speed_of_megabits,
};
use descriptors::{guessed_speed, interface_count};
pub use kernel::{
    EAGAIN, EBUSY, EINTR, EINVAL, ENODEV, EPIPE, Errno, IsoFrame, Kernel, Ready, URB_BULK,
    URB_CONTROL, URB_INTERRUPT, URB_ISO, URB_ISO_ASAP, URB_SHORT_NOT_OK, URB_ZERO_PACKET, Urb,
    UrbBox, frames_of,
};

/// How long a reaper sleeps when nothing completes; only closing waits for it.
const POLL: Duration = Duration::from_millis(100);
/// How long closing waits for discarded URBs to come back before it closes the descriptor.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// Cap per-device failed-URB diagnostic log lines so a misbehaving endpoint cannot spam logs.
const MAX_ERROR_LOGS: u8 = 16;
const HID_REPORT: u8 = 4;
/// Keep at most one header per possible endpoint address, never its transfer buffer.
const MAX_SPARE_URBS: usize = 32;

fn format_ifaces(ifaces: &[u8]) -> String {
    let mut out = String::new();
    for (i, iface) in ifaces.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        use std::fmt::Write as _;
        let _ = write!(out, "{iface}");
    }
    out
}

fn log_urb_error(
    state: &mut State,
    stage: &str,
    endpoint: u8,
    setup: Option<[u8; 8]>,
    status: i32,
) {
    if status == 0 || status == wire::ENOENT || status == wire::ECONNRESET {
        return;
    }
    if state.error_logs >= MAX_ERROR_LOGS {
        return;
    }
    state.error_logs += 1;
    if let Some(s) = setup {
        let value = u16::from_le_bytes([s[2], s[3]]);
        let index = u16::from_le_bytes([s[4], s[5]]);
        let len = u16::from_le_bytes([s[6], s[7]]);
        super::warn(&format!(
            "usb usbfs {stage} failed: ep={endpoint:#04x} bmReq={:#04x} bReq={:#04x} wVal={value:#06x} wIdx={index:#06x} wLen={len} status={status}",
            s[0], s[1]
        ));
    } else {
        super::warn(&format!(
            "usb usbfs {stage} failed: ep={endpoint:#04x} status={status}"
        ));
    }
}

/// What a completed URB answers.
enum Shape {
    Control([u8; 8]),
    Plain,
    /// The packets asked, in the order asked.
    Iso(Vec<IsoPacket>),
}

/// A URB the kernel has.
struct Flight {
    seqnum: u32,
    urb: UrbBox,
    buffer: Vec<u8>,
    direction: Direction,
    length: u32,
    shape: Shape,
    done: Completion,
}

impl Flight {
    fn is_control(&self) -> bool {
        matches!(self.shape, Shape::Control(_))
    }

    fn setup(&self) -> Option<[u8; 8]> {
        match self.shape {
            Shape::Control(setup) => Some(setup),
            _ => None,
        }
    }

    fn into_reply(mut self) -> (Completion, Reply, UrbBox) {
        let urb = self.urb.urb();
        let actual = usize::try_from(urb.actual_length).unwrap_or(0);
        let mut reply = Reply {
            status: urb.status,
            start_frame: urb.start_frame,
            ..Reply::default()
        };
        match &self.shape {
            Shape::Control(_) | Shape::Plain => {
                // A control URB's data follows its setup packet.
                let skip = if matches!(self.shape, Shape::Control(_)) {
                    8
                } else {
                    0
                };
                let actual = actual.min(self.length as usize);
                match self.direction {
                    Direction::In => {
                        let end = (skip + actual).min(self.buffer.len());
                        if skip == 0 {
                            self.buffer.truncate(end);
                        } else if end > skip {
                            self.buffer.copy_within(skip..end, 0);
                            self.buffer.truncate(end - skip);
                        } else {
                            self.buffer.clear();
                        }
                        reply.data = self.buffer;
                    }
                    Direction::Out => reply.sent = actual as u32,
                }
            }
            Shape::Iso(asked) => {
                let mut at = 0usize;
                let mut sent = 0u32;
                for (packet, frame) in asked.iter().zip(self.urb.frames()) {
                    let actual = frame.actual_length.min(packet.length);
                    if self.direction == Direction::In {
                        let end = (at + actual as usize).min(self.buffer.len());
                        reply.data.extend_from_slice(&self.buffer[at.min(end)..end]);
                    }
                    sent += actual;
                    reply.iso.push(IsoPacket {
                        actual_length: actual,
                        status: frame.status as i32,
                        ..*packet
                    });
                    at += packet.length as usize;
                }
                if self.direction == Direction::Out {
                    reply.sent = sent;
                }
                reply.error_count = u32::try_from(urb.error_count).unwrap_or(0);
            }
        }
        (self.done, reply, self.urb)
    }
}

struct State {
    flights: HashMap<usize, Flight>,
    /// URBs and DMA buffers orphaned on unplug; kept alive until [`UsbfsDevice::close`] closes the fd.
    orphaned: Vec<(UrbBox, Vec<u8>)>,
    seqnums: HashMap<u32, usize>,
    next: usize,
    device: wire::Device,
    claimed: Vec<u8>,
    /// Interfaces whose kernel driver was unbound to claim them; bound again on close.
    disconnected: Vec<u8>,
    /// Active alternate setting per interface (`SET_INTERFACE`, default 0).
    active_alts: HashMap<u8, u8>,
    /// Resolved on first submit after a configuration, alternate setting or reset.
    endpoint_kinds: [Option<u8>; 32],
    /// Reaped bulk and interrupt headers only. Outstanding URBs stay in `flights`.
    spare_urbs: Vec<UrbBox>,
    /// USB 2.0 EP0 is strictly half-duplex; serialize control URBs so concurrent
    /// composite-interface descriptor fetches never collide in HCDs (nightjar#242).
    ep0_in_flight: bool,
    ep0_queue: VecDeque<(Transfer, Completion)>,
    error_logs: u8,
    descriptors_seen: u8,
    interrupt_started: bool,
    closed: bool,
    /// Unplugged: nothing submits any more.
    gone: bool,
    /// Number of threads currently running `Inner::intercept()` against `kernel` without holding
    /// `state`. `UsbfsDevice::close()` waits until this drops to 0 before releasing interfaces,
    /// reconnecting kernel drivers, or closing the fd.
    intercepting: usize,
}

impl State {
    fn kind_of(&mut self, descriptors: &Descriptors, address: u8) -> u8 {
        // Put the direction bit next to the endpoint number. Addresses with
        // reserved bits set fall outside the table and cannot alias a valid one.
        let index = usize::from(address.rotate_left(1));
        if let Some(Some(kind)) = self.endpoint_kinds.get(index) {
            return *kind;
        }
        let found = descriptors
            .configuration(self.device.configuration)
            .and_then(|c| c.endpoint_type(address, &self.active_alts))
            .or_else(|| {
                descriptors
                    .configurations
                    .iter()
                    .find_map(|c| c.endpoint_type(address, &self.active_alts))
            });
        let kind = match found {
            Some(1) => URB_ISO,
            Some(3) => URB_INTERRUPT,
            _ => URB_BULK,
        };
        if let Some(slot) = self.endpoint_kinds.get_mut(index) {
            *slot = Some(kind);
        }
        kind
    }
}

struct InterceptGuard<'a, K>(&'a Inner<K>);

impl<K> Drop for InterceptGuard<'_, K> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.intercepting = state.intercepting.saturating_sub(1);
        if state.intercepting == 0 {
            self.0.intercept_done.notify_all();
        }
    }
}

struct Inner<K> {
    kernel: K,
    descriptors: Descriptors,
    state: Mutex<State>,
    intercept_done: std::sync::Condvar,
    reaper: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl<K> Inner<K> {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A [`UsbDevice`] on usbfs.
pub struct UsbfsDevice<K: Kernel> {
    inner: Arc<Inner<K>>,
}

impl<K: Kernel> UsbfsDevice<K> {
    /// Takes over the device `kernel` has open at `path` (its device node, which names its
    /// bus and address): reads its descriptors and speed, claims every interface of the active
    /// configuration, unbinding kernel drivers that have one, and starts its reaper. Closes
    /// `kernel` when it fails.
    pub fn open(kernel: K, path: &str) -> Result<Self, String> {
        match Self::try_open(&kernel, path) {
            Ok((descriptors, device)) => {
                let inner = Arc::new(Inner {
                    kernel,
                    descriptors,
                    state: Mutex::new(State {
                        flights: HashMap::new(),
                        orphaned: Vec::new(),
                        seqnums: HashMap::new(),
                        next: 1,
                        device,
                        claimed: Vec::new(),
                        disconnected: Vec::new(),
                        active_alts: HashMap::new(),
                        endpoint_kinds: [None; 32],
                        spare_urbs: Vec::new(),
                        ep0_in_flight: false,
                        ep0_queue: VecDeque::new(),
                        error_logs: 0,
                        descriptors_seen: 0,
                        interrupt_started: false,
                        closed: false,
                        gone: false,
                        intercepting: 0,
                    }),
                    intercept_done: std::sync::Condvar::new(),
                    reaper: Mutex::new(None),
                });
                let configuration = inner.state().device.configuration;
                if let Err(e) = claim_all(&inner, configuration) {
                    let (vendor, product) = {
                        let state = inner.state();
                        (state.device.vendor, state.device.product)
                    };
                    super::warn(&format!(
                        "usb usbfs open failed: vid={vendor:#06x} pid={product:#06x} cfg={configuration}: {e}",
                    ));
                    release_all(&inner);
                    reconnect_all(&inner);
                    inner.kernel.close();
                    return Err(e);
                }
                let open_line = {
                    let state = inner.state();
                    let dev = &state.device;
                    let ifaces = format_ifaces(&state.claimed);
                    let detached = format_ifaces(&state.disconnected);
                    format!(
                        "usb usbfs open: vid={:#06x} pid={:#06x} cfg={} speed={} ifaces=[{ifaces}] detached=[{detached}]",
                        dev.vendor, dev.product, dev.configuration, dev.speed
                    )
                };
                super::warn(&open_line);
                let reaping = inner.clone();
                let spawned = std::thread::Builder::new()
                    .name("usb-reaper".into())
                    .spawn(move || reap_loop(&reaping));
                match spawned {
                    Ok(thread) => {
                        *inner.reaper.lock().unwrap_or_else(PoisonError::into_inner) = Some(thread)
                    }
                    Err(e) => {
                        release_all(&inner);
                        reconnect_all(&inner);
                        inner.kernel.close();
                        return Err(format!("no reaper thread: {e}"));
                    }
                }
                Ok(Self { inner })
            }
            Err(e) => {
                kernel.close();
                Err(e)
            }
        }
    }

    fn try_open(kernel: &K, path: &str) -> Result<(Descriptors, wire::Device), String> {
        let raw = kernel
            .descriptors()
            .map_err(|e| format!("its descriptors did not read: {e}"))?;
        let descriptors =
            Descriptors::parse(&raw).map_err(|e| format!("its descriptors are broken: {e}"))?;
        let configuration = match kernel.configuration() {
            Ok(configuration) => configuration,
            Err(EPIPE)
                if descriptors.configurations.len() == 1
                    && descriptors.configurations[0].value != 0 =>
            {
                let sole = descriptors.configurations[0].value;
                super::warn(&format!(
                    "USB: {path} stalled GET_CONFIGURATION ({EPIPE}); taking its sole configuration {sole} from its descriptors"
                ));
                sole
            }
            Err(e) => return Err(format!("its configuration did not read: {e}")),
        };
        let speed = match kernel.speed() {
            Ok(speed) if speed != 0 => speed,
            unknown => {
                let speed = guessed_speed(kernel, &raw);
                let why = match unknown {
                    Err(e) => e.to_string(),
                    Ok(_) => "unknown".into(),
                };
                super::warn(&format!(
                    "USB: the kernel does not say the speed of {path} ({why}); taken as {speed} from its descriptors"
                ));
                speed
            }
        };
        let (busnum, devnum) =
            bus_and_device(path).ok_or_else(|| format!("{path:?} is not a USB device node"))?;
        let device = wire::Device {
            path: path.to_owned(),
            busid: format!("{busnum}-{devnum}"),
            busnum,
            devnum,
            speed,
            vendor: descriptors.vendor,
            product: descriptors.product,
            bcd_device: descriptors.bcd_device,
            class: descriptors.class,
            subclass: descriptors.subclass,
            protocol: descriptors.protocol,
            configuration,
            configurations: descriptors.configurations.len().min(255) as u8,
            interfaces: interface_count(&descriptors, configuration),
        };
        Ok((descriptors, device))
    }

    /// The URB and buffer for `transfer`, moving `transfer`'s OUT payload/iso list when used.
    fn build(&self, transfer: &mut Transfer) -> Result<(UrbBox, Vec<u8>, Shape), i32> {
        if transfer.is_control() {
            return build_control(transfer);
        }
        let spare = {
            let mut state = self.inner.state();
            if state.closed {
                return Err(wire::ESHUTDOWN);
            }
            if state.gone {
                return Err(wire::ENODEV);
            }
            if transfer.is_isochronous() {
                None
            } else {
                state.spare_urbs.pop()
            }
        };
        let address = transfer.endpoint
            | if transfer.direction == Direction::In {
                0x80
            } else {
                0
            };
        let length = transfer.length as usize;
        let (mut urb, buffer, shape) = if transfer.is_isochronous() {
            // The host names the lengths and offsets: in u64 and checked, so no sum wraps (a
            // 32-bit usize would) into a buffer shorter than the packets the kernel fills.
            let total: u64 = transfer.iso.iter().map(|p| u64::from(p.length)).sum();
            if total > length as u64 {
                return Err(wire::EINVAL);
            }
            let total = total as usize;
            let mut buffer = Vec::with_capacity(total);
            match transfer.direction {
                // usbfs takes the packets back to back; USB/IP places them at their offsets.
                Direction::Out => {
                    for packet in &transfer.iso {
                        let end = packet.offset.checked_add(packet.length);
                        let (start, end) =
                            (packet.offset as usize, end.ok_or(wire::EINVAL)? as usize);
                        let data = transfer.data.get(start..end).ok_or(wire::EINVAL)?;
                        buffer.extend_from_slice(data);
                    }
                }
                Direction::In => buffer.resize(total, 0),
            }
            let mut urb = UrbBox::new(transfer.iso.len());
            for (frame, packet) in urb.frames_mut().iter_mut().zip(&transfer.iso) {
                frame.length = packet.length;
            }
            let raw = urb.urb_mut();
            raw.kind = URB_ISO;
            raw.flags = URB_ISO_ASAP;
            raw.number_of_packets = transfer.iso.len() as i32;
            (urb, buffer, Shape::Iso(std::mem::take(&mut transfer.iso)))
        } else {
            let buffer = match transfer.direction {
                Direction::Out => std::mem::take(&mut transfer.data),
                Direction::In => vec![0; length],
            };
            let mut urb = spare.unwrap_or_else(|| UrbBox::new(0));
            let raw = urb.urb_mut();
            raw.flags = match transfer.direction {
                Direction::In => transfer.flags & URB_SHORT_NOT_OK,
                Direction::Out => transfer.flags & URB_ZERO_PACKET,
            };
            (urb, buffer, Shape::Plain)
        };
        let raw = urb.urb_mut();
        // Set full endpoint address (0x80 for IN control, 0x00 for OUT control) so vendor
        // kernels checking uurb->endpoint before inspecting the setup packet accept IN control.
        raw.endpoint = address;
        raw.buffer_length = i32::try_from(buffer.len()).map_err(|_| wire::EINVAL)?;
        Ok((urb, buffer, shape))
    }
}

/// Returns whether an EP0 control request is handled locally: standard `GET_CONFIGURATION`
/// (answered from authoritative tracked state so dongles whose firmware stalls EP0 never break
/// host enumeration even when sysfs supplied the initial value), or a state-changing kernel ioctl
/// (`SET_CONFIGURATION`, `SET_INTERFACE`, `CLEAR_FEATURE(ENDPOINT_HALT)`, or `SET_FEATURE(PORT_RESET)`).
fn is_intercepted(transfer: &Transfer) -> bool {
    let setup = transfer.setup;
    let value = u16::from_le_bytes([setup[2], setup[3]]);
    let index = u16::from_le_bytes([setup[4], setup[5]]);
    if setup[0] == 0x80
        && setup[1] == 8
        && value == 0
        && index == 0
        && transfer.direction == Direction::In
        && transfer.length >= 1
    {
        return true;
    }
    matches!(
        (setup[0], setup[1], value),
        (0x00, 9, _) | (0x01, 11, _) | (0x02, 1, 0) | (0x23, 3, 4)
    )
}

impl<K: Kernel> Inner<K> {
    /// A standard request handled locally (`GET_CONFIGURATION` from tracked state, or a
    /// state-changing kernel ioctl); None for any other, which goes to the device.
    fn intercept(&self, transfer: &Transfer) -> Option<Reply> {
        let setup = transfer.setup;
        let value = u16::from_le_bytes([setup[2], setup[3]]);
        let index = u16::from_le_bytes([setup[4], setup[5]]);
        if setup[0] == 0x80
            && setup[1] == 8
            && value == 0
            && index == 0
            && transfer.direction == Direction::In
            && transfer.length >= 1
        {
            let configuration = self.state().device.configuration;
            return Some(Reply {
                data: vec![configuration],
                ..Reply::default()
            });
        }
        let result = match (setup[0], setup[1]) {
            // SET_CONFIGURATION.
            (0x00, 9) => self.set_configuration(value as u8),
            // SET_INTERFACE.
            (0x01, 11) => self.set_interface(index as u8, value as u8),
            // CLEAR_FEATURE(ENDPOINT_HALT).
            (0x02, 1) if value == 0 => self.kernel.clear_halt(index as u8),
            // SET_FEATURE(PORT_RESET) to the port the device sits on.
            (0x23, 3) if value == 4 => self.reset(),
            _ => return None,
        };
        Some(match result {
            Ok(()) => Reply::default(),
            Err(e) => {
                let status = e.status();
                {
                    let mut state = self.state();
                    log_urb_error(&mut state, "intercept", 0, Some(setup), status);
                }
                if (setup[0], setup[1]) == (0x00, 9) && status == wire::ENOSPC {
                    super::warn(&format!(
                        "usb SET_CONFIGURATION({}) rejected by client USB host controller (status={} / ENOSPC: periodic endpoint bandwidth limit); device remains unconfigured",
                        value as u8, status
                    ));
                }
                Reply::failed(status)
            }
        })
    }

    fn set_interface(&self, interface: u8, alternate: u8) -> Result<(), Errno> {
        let (current_alt, multi) = {
            let state = self.state();
            let current_alt = state.active_alts.get(&interface).copied().unwrap_or(0);
            let multi = self
                .descriptors
                .configuration(state.device.configuration)
                .is_some_and(|c| c.has_multiple_alts(interface));
            (current_alt, multi)
        };
        // Skip redundant SET_INTERFACE(alt 0) on single-alt interfaces (mirrors set_configuration):
        // some Android TV HCDs glitch endpoints if USBDEVFS_SETINTERFACE runs right before HID
        // report descriptor fetches (nightjar#242).
        if alternate == current_alt && !multi {
            return Ok(());
        }
        self.kernel.set_interface(interface, alternate)?;
        let mut state = self.state();
        state.active_alts.insert(interface, alternate);
        state.endpoint_kinds.fill(None);
        Ok(())
    }

    fn set_configuration(&self, value: u8) -> Result<(), Errno> {
        let current = self.state().device.configuration;
        // Android configured the device already, and the host's driver picks the same one:
        // nothing changes, and the kernel would refuse it while interfaces are claimed.
        if value == current {
            return Ok(());
        }
        super::warn(&format!(
            "usb usbfs host requested configuration change: {current} -> {value}"
        ));
        release_all(self);
        if let Err(e) = self.kernel.set_configuration(value) {
            // Still in the old one.
            let _ = claim_all(self, current);
            return Err(e);
        }
        {
            let mut state = self.state();
            state.device.configuration = value;
            state.device.interfaces = interface_count(&self.descriptors, value);
            state.active_alts.clear();
            state.endpoint_kinds.fill(None);
        }
        claim_all(self, value).map_err(|_| EBUSY)
    }

    fn reset(&self) -> Result<(), Errno> {
        let device = self.state().device.clone();
        super::warn(&format!(
            "usb usbfs host requested port reset: vid={:#06x} pid={:#06x}",
            device.vendor, device.product
        ));
        self.kernel.reset()?;
        // A reset unbinds usbfs from the interfaces and resets alternate settings to 0.
        let configuration = {
            let mut state = self.state();
            state.claimed.clear();
            state.active_alts.clear();
            state.endpoint_kinds.fill(None);
            state.device.configuration
        };
        claim_all(self, configuration).map_err(|_| EBUSY)
    }
}

/// Build a control URB for EP0 (`address` direction bit derived from `bmRequestType` `setup[0] & 0x80`).
fn build_control(transfer: &Transfer) -> Result<(UrbBox, Vec<u8>, Shape), i32> {
    let address = (transfer.endpoint & 0x7f) | (transfer.setup[0] & 0x80);
    let length = transfer.length as usize;
    let mut buffer = Vec::with_capacity(8 + length);
    buffer.extend_from_slice(&transfer.setup);
    match transfer.direction {
        Direction::Out => buffer.extend_from_slice(&transfer.data),
        Direction::In => buffer.resize(8 + length, 0),
    }
    let mut urb = UrbBox::new(0);
    let raw = urb.urb_mut();
    raw.kind = URB_CONTROL;
    // Set full endpoint address (0x80 for IN control, 0x00 for OUT control) from bmRequestType
    // so vendor kernels checking uurb->endpoint before inspecting the setup packet accept IN
    // control even for zero-length IN requests where USB/IP direction may be Out.
    raw.endpoint = address;
    raw.buffer_length = i32::try_from(buffer.len()).map_err(|_| wire::EINVAL)?;
    Ok((urb, buffer, Shape::Control(transfer.setup)))
}

/// Submit one built URB to the kernel under `state`. For control transfers, sets
/// `state.ep0_in_flight` on success and returns the failed completion on immediate error.
fn submit_built<K: Kernel>(
    inner: &Inner<K>,
    state: &mut State,
    transfer: &Transfer,
    urb: UrbBox,
    buffer: Vec<u8>,
    shape: Shape,
    done: Completion,
) -> Result<(), (Completion, i32)> {
    let is_control = matches!(shape, Shape::Control(_));
    let id = state.next;
    state.next = state.next.wrapping_add(1).max(1);
    let mut flight = Flight {
        seqnum: transfer.seqnum,
        urb,
        buffer,
        direction: transfer.direction,
        length: transfer.length,
        shape,
        done,
    };
    let raw = flight.urb.as_ptr();
    let endpoint = flight.urb.urb().endpoint;
    let setup = flight.setup();
    {
        let urb = flight.urb.urb_mut();
        if matches!(flight.shape, Shape::Plain) {
            // Resolve under the submit lock so settings cannot change between
            // this lookup and submission. Only requests with packets use ISO.
            urb.kind = match state.kind_of(&inner.descriptors, endpoint) {
                URB_INTERRUPT => URB_INTERRUPT,
                _ => URB_BULK,
            };
        }
        urb.buffer = flight.buffer.as_mut_ptr();
        urb.usercontext = id;
    }
    let first_poll =
        !state.interrupt_started && endpoint & 0x80 != 0 && flight.urb.urb().kind == URB_INTERRUPT;
    // In the table first: the reaper may reap it before the submit returns, and waits for
    // this lock to find it.
    state.flights.insert(id, flight);
    state.seqnums.insert(transfer.seqnum, id);
    if is_control {
        state.ep0_in_flight = true;
    }
    // The flight owns the URB and its buffer until it is reaped, and closing frees them only
    // after the descriptor closed.
    if let Err(e) = unsafe { inner.kernel.submit(raw) } {
        let status = e.status();
        log_urb_error(state, "submit", endpoint, setup, status);
        if is_control {
            state.ep0_in_flight = false;
        }
        if state.seqnums.get(&transfer.seqnum) == Some(&id) {
            state.seqnums.remove(&transfer.seqnum);
        }
        if let Some(flight) = state.flights.remove(&id) {
            return Err((flight.done, status));
        }
    } else if first_poll {
        state.interrupt_started = true;
        super::warn(&format!(
            "usb usbfs first interrupt IN request: ep={endpoint:#04x}"
        ));
    }
    Ok(())
}

/// Pop and execute/submit queued EP0 control transfers while no EP0 transfer is active.
/// Intercepted EP0 ioctls run outside `state`'s lock while holding `ep0_in_flight = true` so
/// they serialize strictly with normal EP0 URBs and never collide on EP0 (nightjar#242).
fn pump_ep0_queue<K: Kernel>(inner: &Inner<K>) {
    loop {
        enum Next {
            Intercept(Transfer, Completion),
            Failed(Completion, i32),
            Done,
        }
        let next = {
            let mut state = inner.state();
            if state.ep0_in_flight || state.closed || state.gone {
                Next::Done
            } else if let Some((transfer, done)) = state.ep0_queue.pop_front() {
                if is_intercepted(&transfer) {
                    state.ep0_in_flight = true;
                    state.intercepting += 1;
                    Next::Intercept(transfer, done)
                } else {
                    match build_control(&transfer) {
                        Ok((urb, buffer, shape)) => match submit_built(
                            inner, &mut state, &transfer, urb, buffer, shape, done,
                        ) {
                            Ok(()) => Next::Done,
                            Err((failed_done, status)) => Next::Failed(failed_done, status),
                        },
                        Err(status) => Next::Failed(done, status),
                    }
                }
            } else {
                Next::Done
            }
        };
        match next {
            Next::Intercept(transfer, done) => {
                let guard = InterceptGuard(inner);
                let reply = inner.intercept(&transfer).unwrap_or_default();
                drop(guard);
                inner.state().ep0_in_flight = false;
                done.complete(reply);
            }
            Next::Failed(done, status) => {
                done.complete(Reply::failed(status));
            }
            Next::Done => break,
        }
    }
}

/// Claims every interface of `configuration`, unbinding the kernel's driver from one it has.
fn claim_all<K: Kernel>(inner: &Inner<K>, configuration: u8) -> Result<(), String> {
    let Some(config) = inner.descriptors.configuration(configuration) else {
        return Ok(());
    };
    for interface in config.interfaces.iter().map(|i| i.number) {
        if inner.state().claimed.contains(&interface) {
            continue;
        }
        match inner.kernel.claim(interface) {
            Ok(()) => {}
            Err(EBUSY) => {
                inner.kernel.disconnect_driver(interface).map_err(|e| {
                    format!("interface {interface} is in use and its driver did not let go: {e}")
                })?;
                let mut state = inner.state();
                if !state.disconnected.contains(&interface) {
                    state.disconnected.push(interface);
                }
                drop(state);
                inner
                    .kernel
                    .claim(interface)
                    .map_err(|e| format!("interface {interface} did not claim: {e}"))?;
            }
            Err(e) => return Err(format!("interface {interface} did not claim: {e}")),
        }
        inner.state().claimed.push(interface);
    }
    Ok(())
}

fn release_all<K: Kernel>(inner: &Inner<K>) {
    let claimed = std::mem::take(&mut inner.state().claimed);
    for interface in claimed {
        let _ = inner.kernel.release(interface);
    }
}

fn reconnect_all<K: Kernel>(inner: &Inner<K>) {
    let disconnected = std::mem::take(&mut inner.state().disconnected);
    for interface in disconnected {
        let _ = inner.kernel.connect_driver(interface);
    }
}

fn reap_loop<K: Kernel>(inner: &Inner<K>) {
    let mut deadline = None;
    loop {
        {
            let state = inner.state();
            if state.flights.is_empty() && (state.closed || state.gone) {
                return;
            }
            if state.closed
                && *deadline.get_or_insert_with(|| Instant::now() + CLOSE_WAIT) < Instant::now()
            {
                // What is left stays with the state; closing frees it after the descriptor.
                return;
            }
        }
        match inner.kernel.wait(POLL) {
            Ok(Ready::Completed) => {
                if !drain(inner) {
                    return unplugged(inner);
                }
            }
            Ok(Ready::Idle) | Err(EINTR) => {}
            Ok(Ready::Gone) | Err(_) => {
                drain(inner);
                return unplugged(inner);
            }
        }
    }
}

/// Reaps and answers every completed URB; false once the device is gone.
fn drain<K: Kernel>(inner: &Inner<K>) -> bool {
    loop {
        match inner.kernel.reap() {
            Ok(Some(urb)) => complete(inner, urb),
            Ok(None) | Err(EAGAIN) => return true,
            Err(EINTR) => {}
            Err(_) => return false,
        }
    }
}

fn complete<K: Kernel>(inner: &Inner<K>, urb: *mut Urb) {
    let (flight, was_control, recycle) = {
        let mut state = inner.state();
        // The id the URB was submitted with; the kernel leaves it alone.
        let id = unsafe { (*urb).usercontext };
        let Some(flight) = state.flights.remove(&id) else {
            return;
        };
        if state.seqnums.get(&flight.seqnum) == Some(&id) {
            state.seqnums.remove(&flight.seqnum);
        }
        let was_control = flight.is_control();
        if was_control {
            state.ep0_in_flight = false;
        }
        let status = flight.urb.urb().status;
        if status != 0 {
            log_urb_error(
                &mut state,
                "reap",
                flight.urb.urb().endpoint,
                flight.setup(),
                status,
            );
        }
        if status == 0
            && let Some([0x80 | 0x81, 6, _, kind, ..]) = flight.setup()
        {
            let bit = match kind {
                1 => 1,
                2 => 2,
                0x22 => HID_REPORT,
                _ => 0,
            };
            let length = flight.urb.urb().actual_length;
            if length > 0 && bit != 0 && state.descriptors_seen & bit == 0 {
                state.descriptors_seen |= bit;
                super::warn(&format!("usb usbfs descriptor {kind:#04x}: {length} bytes"));
            }
        }
        // Keep the lock only for the plain path (a length check and a
        // truncate). Control and ISO payloads can require much larger copies.
        let recycle = (matches!(flight.shape, Shape::Plain)
            && !state.closed
            && !state.gone
            && state.spare_urbs.len() < MAX_SPARE_URBS)
            .then_some(state);
        (flight, was_control, recycle)
    };
    let (done, reply, mut urb) = flight.into_reply();
    if let Some(mut state) = recycle {
        *urb.urb_mut() = Urb::default();
        state.spare_urbs.push(urb);
    }
    done.complete(reply);
    if was_control {
        pump_ep0_queue(inner);
    }
}

/// The device was unplugged: nothing reaps any more, so what the kernel still has fails here.
/// Keep the URBs and their DMA buffers alive until [`UsbfsDevice::close`] closes the descriptor.
fn unplugged<K: Kernel>(inner: &Inner<K>) {
    let dones: Vec<Completion> = {
        let mut state = inner.state();
        if !state.closed {
            super::warn(&format!(
                "usb usbfs device gone: vid={:#06x} pid={:#06x}",
                state.device.vendor, state.device.product
            ));
        }
        state.gone = true;
        state.spare_urbs.clear();
        state.ep0_in_flight = false;
        state.seqnums.clear();
        let flights: Vec<Flight> = state.flights.drain().map(|(_, f)| f).collect();
        let mut dones = Vec::with_capacity(flights.len() + state.ep0_queue.len());
        for flight in flights {
            state.orphaned.push((flight.urb, flight.buffer));
            dones.push(flight.done);
        }
        for (_, done) in state.ep0_queue.drain(..) {
            dones.push(done);
        }
        dones
    };
    for done in dones {
        done.complete(Reply::failed(wire::ENODEV));
    }
}

impl<K: Kernel> UsbDevice for UsbfsDevice<K> {
    fn describe(&self) -> wire::Device {
        self.inner.state().device.clone()
    }

    fn class(&self) -> u8 {
        let device = self.describe();
        if device.class != 0 {
            return device.class;
        }
        self.inner
            .descriptors
            .configuration(device.configuration)
            .or(self.inner.descriptors.configurations.first())
            .and_then(|c| c.interfaces.first())
            .map_or(0, |i| i.class)
    }

    fn awaiting_hid_descriptor(&self) -> bool {
        let state = self.inner.state();
        state.device.interfaces == 1
            && self
                .inner
                .descriptors
                .configuration(state.device.configuration)
                .is_some_and(|c| c.interfaces.first().is_some_and(|i| i.class == 3))
            && state.descriptors_seen & HID_REPORT == 0
            && !state.interrupt_started
    }

    fn submit(&self, mut transfer: Transfer, done: Completion) {
        if transfer.is_control() {
            enum Action {
                QueuedOrSubmitted,
                Intercept(Transfer, Completion),
                Failed(Completion, i32),
            }
            let action = {
                let mut state = self.inner.state();
                if state.closed {
                    Action::Failed(done, wire::ESHUTDOWN)
                } else if state.gone {
                    Action::Failed(done, wire::ENODEV)
                } else if state.ep0_in_flight {
                    state.ep0_queue.push_back((transfer, done));
                    Action::QueuedOrSubmitted
                } else if is_intercepted(&transfer) {
                    state.ep0_in_flight = true;
                    state.intercepting += 1;
                    Action::Intercept(transfer, done)
                } else {
                    match build_control(&transfer) {
                        Ok((urb, buffer, shape)) => match submit_built(
                            &self.inner,
                            &mut state,
                            &transfer,
                            urb,
                            buffer,
                            shape,
                            done,
                        ) {
                            Ok(()) => Action::QueuedOrSubmitted,
                            Err((failed_done, status)) => Action::Failed(failed_done, status),
                        },
                        Err(status) => Action::Failed(done, status),
                    }
                }
            };
            match action {
                Action::QueuedOrSubmitted => {}
                Action::Intercept(transfer, done) => {
                    let guard = InterceptGuard(&self.inner);
                    let reply = self.inner.intercept(&transfer).unwrap_or_default();
                    drop(guard);
                    self.inner.state().ep0_in_flight = false;
                    done.complete(reply);
                    pump_ep0_queue(&self.inner);
                }
                Action::Failed(failed_done, status) => {
                    failed_done.complete(Reply::failed(status));
                    pump_ep0_queue(&self.inner);
                }
            }
            return;
        }
        let (urb, buffer, shape) = match self.build(&mut transfer) {
            Ok(built) => built,
            Err(status) => return done.complete(Reply::failed(status)),
        };
        let immediate = {
            let mut state = self.inner.state();
            if state.closed {
                Some((done, wire::ESHUTDOWN))
            } else if state.gone {
                Some((done, wire::ENODEV))
            } else {
                submit_built(&self.inner, &mut state, &transfer, urb, buffer, shape, done).err()
            }
        };
        if let Some((failed_done, status)) = immediate {
            failed_done.complete(Reply::failed(status));
        }
    }

    fn unlink(&self, seqnum: u32) {
        let queued = {
            let mut state = self.inner.state();
            if let Some(pos) = state.ep0_queue.iter().position(|(t, _)| t.seqnum == seqnum) {
                state.ep0_queue.remove(pos).map(|(_, done)| done)
            } else {
                if let Some(id) = state.seqnums.remove(&seqnum)
                    && let Some(flight) = state.flights.get(&id)
                {
                    // Still ours under the lock: the reaper removes it only after taking it. It comes back
                    // with -ENOENT, which the server drops, or completed already (EINVAL here). The lock
                    // stays held: the kernel finds the URB by its address, which a reaped and freed URB
                    // could hand to the next submit, and DISCARDURB only starts the unlink
                    // (usb_unlink_urb), so the reaper waits no longer than the ioctl. Removing `seqnum`
                    // here prevents an immediately reused `seqnum` from colliding with the unlinked flight.
                    let _ = self.inner.kernel.discard(flight.urb.as_ptr());
                }
                None
            }
        };
        if let Some(done) = queued {
            done.complete(Reply::failed(wire::ENOENT));
        }
    }

    fn close(&self) {
        let queued_dones: Vec<Completion> = {
            let mut state = self.inner.state();
            if state.closed {
                return;
            }
            state.closed = true;
            state.spare_urbs.clear();
            state.ep0_in_flight = false;
            // Keep `state` held while calling discard() so reap_loop cannot concurrently reap
            // and free an URB out from under the raw pointer.
            for flight in state.flights.values() {
                let _ = self.inner.kernel.discard(flight.urb.as_ptr());
            }
            state.ep0_queue.drain(..).map(|(_, done)| done).collect()
        };
        for done in queued_dones {
            done.complete(Reply::failed(wire::ESHUTDOWN));
        }
        let reaper = self
            .inner
            .reaper
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(reaper) = reaper
            && reaper.thread().id() != std::thread::current().id()
        {
            let _ = reaper.join();
        }
        // Wait for any in-flight `intercept()` ioctl (`set_configuration`, `set_interface`,
        // `clear_halt`, `reset`) to finish before releasing interfaces, reconnecting kernel
        // drivers, or closing the fd.
        {
            let mut state = self.inner.state();
            while state.intercepting > 0 {
                state = self
                    .inner
                    .intercept_done
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
        release_all(&self.inner);
        reconnect_all(&self.inner);
        self.inner.kernel.close();
        // Whatever the kernel never gave back goes now that it can't write to it.
        let (left, orphaned): (Vec<Flight>, Vec<(UrbBox, Vec<u8>)>) = {
            let mut state = self.inner.state();
            state.seqnums.clear();
            (
                state.flights.drain().map(|(_, f)| f).collect(),
                std::mem::take(&mut state.orphaned),
            )
        };
        drop((left, orphaned));
    }
}

impl<K: Kernel> Drop for UsbfsDevice<K> {
    fn drop(&mut self) {
        UsbDevice::close(self);
    }
}

#[cfg(test)]
#[path = "usbfs_tests.rs"]
mod tests;

#[cfg(test)]
mod ep0_direction_tests {
    use super::*;

    #[test]
    fn build_control_derives_ep0_direction_from_bm_request_type() {
        // Zero-length IN request where USB/IP header direction is Out (0), bmRequestType bit 7 = 1.
        let transfer = Transfer {
            seqnum: 1,
            endpoint: 0,
            direction: Direction::Out,
            flags: 0,
            length: 0,
            start_frame: 0,
            interval: 0,
            setup: [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
            data: Vec::new(),
            iso: Vec::new(),
        };
        let (urb, _, _) = build_control(&transfer).expect("control URB builds");
        assert_eq!(urb.urb().endpoint, 0x80);

        let out_transfer = Transfer {
            setup: [0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
            ..transfer
        };
        assert!(is_intercepted(&out_transfer));
        let (out_urb, _, _) = build_control(&out_transfer).expect("OUT control URB builds");
        assert_eq!(out_urb.urb().endpoint, 0x00);
    }
}
