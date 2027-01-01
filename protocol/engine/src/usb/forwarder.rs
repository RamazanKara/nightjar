//! The control half: which devices the user attached, what the host made of each, and the
//! tunnel thread that serves an attached one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use rubylight_protocol::usb::{UsbMessage, UsbReason, UsbState, TOKEN_BYTES};

use super::server::{serve, UsbDevice};
use super::Tunnel;
use crate::control::{ClientMessage, SendError};

/// How many ended attachments the list keeps, newest last, so the user sees why one ended.
const ENDED_KEPT: usize = 16;

/// Where one attachment stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Asked the host; waiting for its token.
    Asking,
    /// The host takes the device once `reason` is over: its screen is locked. Until then the
    /// device is given back, so that it works here ([`UsbDevice::give_back`]).
    Waiting { reason: UsbReason },
    /// The host takes the device now, which was given back while it waited: the app opens it
    /// again and hands it to [`Forwarder::resume`].
    Ready,
    /// Opening the tunnel; the host's driver imports the device.
    Opening,
    /// The host's driver has the device.
    Attached,
    /// Over: as the host said, or `Detached` with no reason when the user detached it here.
    /// `error` says what failed on this side.
    Ended {
        state: UsbState,
        reason: UsbReason,
        error: Option<String>,
    },
}

/// One device the user attached in this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub request_id: u32,
    pub busid: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub class: u8,
    pub speed: u8,
    pub phase: Phase,
}

impl Attachment {
    pub fn is_active(&self) -> bool {
        !matches!(self.phase, Phase::Ended { .. })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AttachError {
    /// The session ended.
    Ended,
    /// The device is attached or being attached already.
    Busy,
    /// Its busid or name breaks the message's rules.
    Invalid,
    /// The control stream refused the request: [`SendError::Unsupported`] when the host does
    /// not forward USB devices.
    Send(SendError),
}

impl std::fmt::Display for AttachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ended => f.write_str("the stream ended"),
            Self::Busy => f.write_str("the device is attached already"),
            Self::Invalid => f.write_str("the device's busid or name does not fit"),
            Self::Send(SendError::Unsupported) => {
                f.write_str("the host does not forward USB devices")
            }
            Self::Send(e) => write!(f, "the request did not go out: {e:?}"),
        }
    }
}

impl std::error::Error for AttachError {}

type SendFn = dyn Fn(ClientMessage) -> Result<(), SendError> + Send + Sync;
type OpenFn = dyn Fn(&[u8; TOKEN_BYTES]) -> Result<Arc<dyn Tunnel>, String> + Send + Sync;
type ChangedFn = dyn Fn() + Send + Sync;

const DETACH_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

struct ServedSignal {
    state: Mutex<(bool, Option<ThreadId>)>,
    cvar: Condvar,
}

impl ServedSignal {
    fn new(thread_id: ThreadId) -> Self {
        Self {
            state: Mutex::new((false, Some(thread_id))),
            cvar: Condvar::new(),
        }
    }

    fn finish(&self) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = (true, None);
        self.cvar.notify_all();
    }

    fn wait(&self) {
        let current = std::thread::current().id();
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.1 == Some(current) {
            return;
        }
        let deadline = Instant::now() + DETACH_WAIT_TIMEOUT;
        while !guard.0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            guard = next;
        }
    }
}

struct Entry {
    attachment: Attachment,
    device: Arc<dyn UsbDevice>,
    /// The device as it was before it was given back, closed when the attachment ends: what it
    /// needs only once, like a share an administrator allowed, it keeps until then.
    given_back: Option<Arc<dyn UsbDevice>>,
    /// Waits with the device open: [`UsbDevice::give_back`] kept it.
    kept: bool,
    /// The host's token while the device is opened again.
    token: Option<[u8; TOKEN_BYTES]>,
    tunnel: Option<Arc<dyn Tunnel>>,
    /// A tunnel thread serves the device, and closes it when it stops.
    serving: bool,
    done: Option<Arc<ServedSignal>>,
}

#[derive(Default)]
struct Table {
    last_id: u32,
    entries: Vec<Entry>,
    ended: bool,
}

/// What ending an entry leaves to do outside the lock.
#[derive(Default)]
struct Cleanup {
    tunnel: Option<Arc<dyn Tunnel>>,
    device: Option<Arc<dyn UsbDevice>>,
    wait_served: Option<Arc<ServedSignal>>,
    given_back: Option<Arc<dyn UsbDevice>>,
}

impl Cleanup {
    fn needs_background(&self) -> bool {
        self.tunnel.is_some() || self.wait_served.is_some()
    }

    fn run(self) {
        if let Some(tunnel) = self.tunnel {
            tunnel.close();
        }
        if let Some(device) = self.device {
            device.close();
        }
        if let Some(done) = self.wait_served {
            done.wait();
        }
        if let Some(device) = self.given_back {
            device.close();
        }
    }
}

impl Table {
    fn active(&mut self, request_id: u32) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .find(|e| e.attachment.request_id == request_id && e.attachment.is_active())
    }

    fn end(
        &mut self,
        request_id: u32,
        state: UsbState,
        reason: UsbReason,
        error: Option<String>,
    ) -> Option<Cleanup> {
        let entry = self.active(request_id)?;
        super::warn(&format!(
            "usb request {request_id} ended: {state:?} reason={reason:?}"
        ));
        entry.attachment.phase = Phase::Ended {
            state,
            reason,
            error,
        };
        let cleanup = Cleanup {
            tunnel: entry.tunnel.take(),
            // A serving thread closes the device once its tunnel closes.
            device: (!entry.serving).then(|| entry.device.clone()),
            wait_served: entry.done.take(),
            given_back: entry.given_back.take(),
        };
        let ended = self
            .entries
            .iter()
            .filter(|e| !e.attachment.is_active())
            .count();
        if ended > ENDED_KEPT
            && let Some(at) = self.entries.iter().position(|e| !e.attachment.is_active())
        {
            self.entries.remove(at);
        }
        Some(cleanup)
    }
}

struct Inner {
    /// Replaced once: when the stream takes over what was attached ahead of it.
    send: Mutex<Arc<SendFn>>,
    /// The messages go over HTTPS, as long as there is no stream.
    ahead: AtomicBool,
    open: Box<OpenFn>,
    changed: Box<ChangedFn>,
    /// Session-scoped cancel fired by [`Forwarder::end`] to abort in-flight `open(&token)` calls.
    cancel: Arc<crate::http::transport::Cancel>,
    table: Mutex<Table>,
    /// Active background cleanups + in-progress `end()` teardown guards, waited on by `end()`.
    cleanups: Mutex<usize>,
    cleanups_idle: Condvar,
}

struct CleanupGuard(Arc<Inner>);

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        self.0.finish_cleanup();
    }
}

impl Inner {
    fn new(
        send: Arc<SendFn>,
        ahead: bool,
        open: impl Fn(&[u8; TOKEN_BYTES]) -> Result<Arc<dyn Tunnel>, String> + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
        cancel: Arc<crate::http::transport::Cancel>,
    ) -> Self {
        Self {
            send: Mutex::new(send),
            ahead: AtomicBool::new(ahead),
            open: Box::new(open),
            changed: Box::new(changed),
            cancel,
            table: Mutex::new(Table::default()),
            cleanups: Mutex::new(0),
            cleanups_idle: Condvar::new(),
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, message: ClientMessage) -> Result<(), SendError> {
        let send = self
            .send
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        send(message)
    }

    fn begin_cleanup(&self) {
        let mut count = self.cleanups.lock().unwrap_or_else(PoisonError::into_inner);
        *count += 1;
    }

    fn finish_cleanup(&self) {
        let mut count = self.cleanups.lock().unwrap_or_else(PoisonError::into_inner);
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.cleanups_idle.notify_all();
        }
    }

    fn wait_cleanups(&self) {
        let mut count = self.cleanups.lock().unwrap_or_else(PoisonError::into_inner);
        while *count > 0 {
            count = self
                .cleanups_idle
                .wait(count)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Runs `cleanup` off the caller thread (e.g. ENet control thread) whenever a tunnel or
    /// serving thread teardown can block for seconds, while tracking completion for `end()`.
    fn run_cleanup_background(self: &Arc<Self>, request_id: u32, cleanup: Cleanup) {
        if !cleanup.needs_background() {
            cleanup.run();
            return;
        }
        self.begin_cleanup();
        let slot = Arc::new(Mutex::new(Some(cleanup)));
        let worker_slot = Arc::clone(&slot);
        let worker_inner = Arc::clone(self);
        if std::thread::Builder::new()
            .name(format!("usb-cleanup-{request_id}"))
            .spawn(move || {
                let _guard = CleanupGuard(worker_inner);
                if let Some(cleanup) = worker_slot
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    cleanup.run();
                }
            })
            .is_err()
        {
            let _guard = CleanupGuard(Arc::clone(self));
            if let Some(cleanup) = slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                cleanup.run();
            }
        }
    }

    /// Tells the host an attachment ended here. The stream may have ended first, when the
    /// host detaches everything itself.
    fn tell_detached(&self, request_id: u32) {
        let _ = self.send(ClientMessage::Usb(UsbMessage::Detach { request_id }));
    }

    fn tunnel(self: &Arc<Self>, request_id: u32, token: [u8; TOKEN_BYTES]) {
        let failed = |inner: &Inner, error: String| {
            let cleanup =
                inner
                    .table()
                    .end(request_id, UsbState::Failed, UsbReason::None, Some(error));
            if let Some(cleanup) = cleanup {
                cleanup.run();
                inner.tell_detached(request_id);
            }
            (inner.changed)();
        };
        let tunnel = match (self.open)(&token) {
            Ok(tunnel) => tunnel,
            Err(e) => {
                super::warn(&format!("usb request {request_id}: tunnel open failed"));
                return failed(self, format!("the USB tunnel did not open: {e}"));
            }
        };
        let served_signal = Arc::new(ServedSignal::new(std::thread::current().id()));
        let device = {
            let mut table = self.table();
            match table.active(request_id) {
                Some(entry) => {
                    entry.tunnel = Some(tunnel.clone());
                    entry.serving = true;
                    entry.done = Some(served_signal.clone());
                    entry.device.clone()
                }
                // Detached while it opened.
                None => {
                    drop(table);
                    return tunnel.close();
                }
            }
        };
        super::warn(&format!("usb request {request_id}: tunnel open"));
        // Closes the tunnel and the device when it returns.
        let served = serve(tunnel, device);
        served_signal.finish();
        // Keep the stage, never the tunnel URL, token or device-supplied error text.
        let outcome = match &served {
            Ok(()) => "closed",
            Err(super::ServeError::Io(_)) => "I/O failed",
            Err(super::ServeError::Protocol(_)) => "invalid USB/IP request",
            Err(super::ServeError::Device(_)) => "invalid device reply",
        };
        super::warn(&format!("usb request {request_id}: tunnel {outcome}"));
        let cleanup = {
            let mut table = self.table();
            match served {
                // The host closed the tunnel; its status says why.
                Ok(()) => table.end(request_id, UsbState::Detached, UsbReason::None, None),
                Err(e) => table.end(
                    request_id,
                    UsbState::Failed,
                    UsbReason::DeviceError,
                    Some(e.to_string()),
                ),
            }
        };
        if let Some(cleanup) = cleanup {
            cleanup.run();
            self.tell_detached(request_id);
        }
        (self.changed)();
    }

    /// Opens the tunnel for `request_id` on a thread, which serves its device there.
    fn open_tunnel(self: &Arc<Self>, request_id: u32, token: [u8; TOKEN_BYTES]) {
        let inner = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("usb-tunnel-{request_id}"))
            .spawn(move || inner.tunnel(request_id, token));
        if let Err(e) = spawned {
            let cleanup = self.table().end(
                request_id,
                UsbState::Failed,
                UsbReason::None,
                Some(format!("no tunnel thread: {e}")),
            );
            if let Some(cleanup) = cleanup {
                cleanup.run();
                self.tell_detached(request_id);
            }
        }
        (self.changed)();
    }

    fn on_message(self: &Arc<Self>, message: UsbMessage) {
        let request_id = message.request_id();
        if let UsbMessage::Status { state, reason, .. } = message {
            super::warn(&format!(
                "usb request {request_id}: PC {state:?} reason={reason:?}"
            ));
        }
        let mut table = self.table();
        let cleanup = match message {
            UsbMessage::TunnelReady { token, .. } => {
                match table.active(request_id) {
                    Some(entry) if entry.attachment.phase == Phase::Asking || entry.kept => {
                        entry.kept = false;
                        entry.attachment.phase = Phase::Opening;
                    }
                    Some(entry) if matches!(entry.attachment.phase, Phase::Waiting { .. }) => {
                        entry.token = Some(token);
                        entry.attachment.phase = Phase::Ready;
                        drop(table);
                        return (self.changed)();
                    }
                    _ => return,
                }
                drop(table);
                return self.open_tunnel(request_id, token);
            }
            UsbMessage::Status {
                state: UsbState::Attached,
                ..
            } => {
                match table.active(request_id) {
                    Some(entry) if entry.attachment.phase == Phase::Opening => {
                        entry.attachment.phase = Phase::Attached;
                    }
                    _ => return,
                }
                None
            }
            UsbMessage::Status {
                state: UsbState::Waiting,
                reason,
                ..
            } => {
                let device = match table.active(request_id) {
                    Some(entry) if entry.attachment.phase == Phase::Asking => {
                        entry.attachment.phase = Phase::Waiting { reason };
                        entry.device.clone()
                    }
                    _ => return,
                };
                drop(table);
                // A keyboard would be dead in the stream until somebody signs in. Before the
                // next message, so that nothing opens the device again while this still holds it.
                let kept = !device.give_back();
                if let Some(entry) = self.table().active(request_id) {
                    entry.kept = kept;
                }
                return (self.changed)();
            }
            UsbMessage::Status { state, reason, .. } => {
                match table.end(request_id, state, reason, None) {
                    Some(cleanup) => Some(cleanup),
                    None => {
                        // A status after the host's own detach says why.
                        let ended = table.entries.iter_mut().rev().find(|e| {
                            e.attachment.request_id == request_id
                                && matches!(e.attachment.phase, Phase::Ended { error: None, .. })
                        });
                        match ended {
                            Some(entry) => {
                                entry.attachment.phase = Phase::Ended {
                                    state,
                                    reason,
                                    error: None,
                                };
                                None
                            }
                            None => return,
                        }
                    }
                }
            }
            UsbMessage::Detach { .. } => {
                super::warn(&format!("usb request {request_id}: PC detach"));
                match table.end(request_id, UsbState::Detached, UsbReason::None, None) {
                    Some(cleanup) => Some(cleanup),
                    None => return,
                }
            }
            UsbMessage::AttachRequest { .. } => return,
        };
        drop(table);
        if let Some(cleanup) = cleanup {
            self.run_cleanup_background(request_id, cleanup);
        }
        (self.changed)();
    }
}

/// Opens tunnels to `host` until `cancel`.
fn opener<P: 'static>(
    host: Arc<crate::http::Client<P>>,
    cancel: &Arc<crate::http::transport::Cancel>,
) -> impl Fn(&[u8; TOKEN_BYTES]) -> Result<Arc<dyn Tunnel>, String> + Send + Sync + 'static {
    let cancel = Arc::clone(cancel);
    move |token| {
        host.open_usb_tunnel_cancellable(token, &cancel)
            .map(|tunnel| Arc::new(tunnel) as Arc<dyn Tunnel>)
            .map_err(|e| e.to_string())
    }
}

/// One session's USB forwarding. Send what it makes on the control stream, hand it every
/// [`ControlEvent::Usb`](crate::control::ControlEvent::Usb), and call [`Forwarder::end`] when
/// the stream ends or drops (dropping it does too).
pub struct Forwarder {
    inner: Arc<Inner>,
}

impl Forwarder {
    /// `send` puts a message on the control stream, `open` opens the USB tunnel for a token,
    /// and `changed` runs after every change to [`Forwarder::list`], from any thread.
    pub fn new(
        send: impl Fn(ClientMessage) -> Result<(), SendError> + Send + Sync + 'static,
        open: impl Fn(&[u8; TOKEN_BYTES]) -> Result<Arc<dyn Tunnel>, String> + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::with_cancel(
            send,
            open,
            changed,
            Arc::new(crate::http::transport::Cancel::default()),
        )
    }

    fn with_cancel(
        send: impl Fn(ClientMessage) -> Result<(), SendError> + Send + Sync + 'static,
        open: impl Fn(&[u8; TOKEN_BYTES]) -> Result<Arc<dyn Tunnel>, String> + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
        cancel: Arc<crate::http::transport::Cancel>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner::new(Arc::new(send), false, open, changed, cancel)),
        }
    }

    /// Opens tunnels to `host`, the host the session streams from.
    pub fn for_host<P: 'static>(
        host: Arc<crate::http::Client<P>>,
        send: impl Fn(ClientMessage) -> Result<(), SendError> + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let cancel = Arc::new(crate::http::transport::Cancel::default());
        Self::with_cancel(send, opener(host, &cancel), changed, cancel)
    }

    /// Asks the host to attach `device`, which the user picked, and returns its request id.
    /// The list follows what becomes of it.
    pub fn attach(&self, device: Arc<dyn UsbDevice>, name: &str) -> Result<u32, AttachError> {
        let described = device.describe();
        let (request_id, message) = {
            let mut table = self.inner.table();
            if table.ended {
                drop(table);
                device.close();
                return Err(AttachError::Ended);
            }
            if table
                .entries
                .iter()
                .any(|e| e.attachment.is_active() && e.attachment.busid == described.busid)
            {
                drop(table);
                device.close();
                return Err(AttachError::Busy);
            }
            let mut request_id = table.last_id.wrapping_add(1);
            if request_id == 0 {
                request_id = 1;
            }
            let attachment = Attachment {
                request_id,
                busid: described.busid.clone(),
                name: name.to_owned(),
                vid: described.vendor,
                pid: described.product,
                class: device.class(),
                speed: u8::try_from(described.speed).unwrap_or(0),
                phase: Phase::Asking,
            };
            let message = ClientMessage::Usb(UsbMessage::AttachRequest {
                request_id,
                vid: attachment.vid,
                pid: attachment.pid,
                class: attachment.class,
                speed: attachment.speed,
                busid: attachment.busid.clone(),
                name: attachment.name.clone(),
            });
            if !message.is_valid() || !rubylight_protocol::usbip::valid_busid(&attachment.busid) {
                drop(table);
                device.close();
                return Err(AttachError::Invalid);
            }
            table.last_id = request_id;
            // In the table before it goes out, so the host's answer finds it.
            table.entries.push(Entry {
                attachment,
                device,
                given_back: None,
                kept: false,
                token: None,
                tunnel: None,
                serving: false,
                done: None,
            });
            (request_id, message)
        };
        super::warn(&format!(
            "usb request {request_id}: requested {:04x}:{:04x}",
            described.vendor, described.product
        ));
        if let Err(e) = self.inner.send(message) {
            super::warn(&format!("usb request {request_id}: send failed"));
            let removed = {
                let mut table = self.inner.table();
                table
                    .entries
                    .iter()
                    .position(|entry| entry.attachment.request_id == request_id)
                    .map(|idx| table.entries.remove(idx))
            };
            if let Some(entry) = removed {
                entry.device.close();
            }
            return Err(AttachError::Send(e));
        }
        (self.inner.changed)();
        Ok(request_id)
    }

    /// Goes on with `request_id`, whose device was given back while the host waited and which the
    /// host takes now ([`Phase::Ready`]): `device` is the same one, opened again. False, with
    /// `device` closed, when the attachment is over or doesn't wait for it.
    pub fn resume(&self, request_id: u32, device: Arc<dyn UsbDevice>) -> bool {
        let token = {
            let mut table = self.inner.table();
            match table.active(request_id) {
                Some(entry) if entry.attachment.busid == device.describe().busid => {
                    entry.token.take().inspect(|_| {
                        entry.given_back =
                            Some(std::mem::replace(&mut entry.device, device.clone()));
                        entry.attachment.phase = Phase::Opening;
                    })
                }
                _ => None,
            }
        };
        let Some(token) = token else {
            device.close();
            return false;
        };
        super::warn(&format!("usb request {request_id}: device opened again"));
        self.inner.open_tunnel(request_id, token);
        true
    }

    /// Detaches `request_id` because the user asked or unplugged it; false when it is not
    /// attached. The host hears so.
    pub fn detach(&self, request_id: u32) -> bool {
        let cleanup = self
            .inner
            .table()
            .end(request_id, UsbState::Detached, UsbReason::None, None);
        let Some(cleanup) = cleanup else {
            return false;
        };
        super::warn(&format!("usb request {request_id}: local detach"));
        self.inner.tell_detached(request_id);
        cleanup.run();
        (self.inner.changed)();
        true
    }

    /// Handles a USB message from the host.
    pub fn on_message(&self, message: UsbMessage) {
        self.inner.on_message(message);
    }

    /// Every attachment of this session, the ended ones last kept included, oldest first.
    pub fn list(&self) -> Vec<Attachment> {
        self.inner
            .table()
            .entries
            .iter()
            .map(|e| e.attachment.clone())
            .collect()
    }

    /// The PC imported this single-interface HID but has yet to read its report descriptor.
    pub fn awaiting_hid_descriptor(&self, request_id: u32) -> bool {
        let device = self
            .inner
            .table()
            .active(request_id)
            .map(|e| e.device.clone());
        device.is_some_and(|d| d.awaiting_hid_descriptor())
    }

    /// Whether [`Self::end`] has been called (the stream ended and no new attachments are accepted).
    pub fn is_ended(&self) -> bool {
        self.inner.table().ended
    }

    /// The stream ended or dropped: everything detaches here (the host detaches its side
    /// itself) and nothing attaches any more.
    pub fn end(&self) {
        let (cleanups, end_guard) = {
            let mut table = self.inner.table();
            if table.ended {
                drop(table);
                self.inner.wait_cleanups();
                return;
            }
            table.ended = true;
            self.inner.begin_cleanup();
            let guard = CleanupGuard(Arc::clone(&self.inner));
            let active: Vec<u32> = table
                .entries
                .iter()
                .filter(|e| e.attachment.is_active())
                .map(|e| e.attachment.request_id)
                .collect();
            let cleanups: Vec<Cleanup> = active
                .into_iter()
                .filter_map(|id| table.end(id, UsbState::Detached, UsbReason::SessionEnd, None))
                .collect();
            (cleanups, guard)
        };
        // Abort any in-flight `open(&token)` TLS/HTTP upgrades promptly.
        self.inner.cancel.cancel();
        for cleanup in cleanups {
            cleanup.run();
        }
        drop(end_guard);
        self.inner.wait_cleanups();
        (self.inner.changed)();
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.end();
    }
}

#[path = "forwarder_ahead.rs"]
mod ahead;
#[cfg(test)]
#[path = "forwarder_tests.rs"]
mod tests;
