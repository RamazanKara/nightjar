//! USB forwarding during a stream (`RustBridge.usb*`): Java hands over a device the user
//! picked and allowed, as its usbfs descriptor; the stream's [`Forwarder`] asks the host and
//! serves it there. The forwarder lives as long as the stream: the first attach makes it,
//! [`end`] (the stream stopping) detaches everything. A device that comes along is attached
//! before the launch, over HTTPS; the stream takes that forwarder over ([`join`]), and a device
//! that is late is attached to the stream. Java hears of every change through
//! `MoonBridge.bridgeClUsbChanged` and reads [`list_json`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use serde_json::{Value, json};

use nightjar_core::control::SendError;
use nightjar_core::usb::{AttachError, Attachment, Forwarder, Phase, UsbDevice, UsbMessage};
use nightjar_core::usb::{UsbReason, UsbState};

use crate::platform;

/// Bounded ring of recent USB forwarding diagnostics (attachment stages and usbfs errors)
/// surfaced in Nightjar's Problem Report so Android TV users without ADB can report them (#242).
const MAX_DIAGNOSTICS: usize = 64;
static DIAGNOSTICS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn record_diagnostic(message: &str) {
    platform::warn(message);
    let mut ring = DIAGNOSTICS.lock().unwrap_or_else(|p| p.into_inner());
    if ring.len() >= MAX_DIAGNOSTICS {
        ring.pop_front();
    }
    ring.push_back(message.to_owned());
}

/// Recent USB forwarding diagnostics joined by newlines, oldest first (empty when none).
pub fn diagnostics_text() -> String {
    let ring = DIAGNOSTICS.lock().unwrap_or_else(|p| p.into_inner());
    let mut out = String::new();
    for (i, line) in ring.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

/// `RustBridge.USB_*`: what `usbAttach` returns instead of a request id.
pub const NO_STREAM: i32 = -1;
pub const BUSY: i32 = -2;
pub const UNSUPPORTED: i32 = -3;
pub const DEVICE_FAILED: i32 = -4;
pub const INVALID: i32 = -5;
pub const HOST_FAILED: i32 = -6;

/// The forwarder and the session (`engine::session_id`) it belongs to.
type Slot = Mutex<Option<(u64, Arc<Forwarder>)>>;

/// Marks a session of ours before there is a stream: with the launch Java named.
const AHEAD: u64 = 1 << 63;

/// The launch that devices come along with, and its stream once that is up. Locked under the
/// slot's lock.
type Launch = Mutex<Option<(u64, Option<u64>)>>;

static LAUNCH: Launch = Mutex::new(None);

static FORWARDER: Slot = Mutex::new(None);

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|p| p.into_inner())
}

/// The stream's forwarder, made by `make` for its session on first use, or the code to return
/// without one. `session` names the running stream; it is asked under the slot's lock, so a stream that
/// stops meanwhile either ends this forwarder after it is stored or is gone before it is
/// made. A forwarder of an earlier stream is replaced, never reused. Returns the replaced
/// one too, to end out of the lock.
#[allow(clippy::type_complexity)]
fn forwarder(
    slot: &Slot,
    session: impl FnOnce() -> Option<u64>,
    make: impl FnOnce(u64) -> Result<Forwarder, String>,
) -> Result<(Arc<Forwarder>, Option<Arc<Forwarder>>), i32> {
    let mut slot = lock(slot);
    let Some(session) = session() else {
        return Err(NO_STREAM);
    };
    let stale = match slot.take() {
        Some((of, forwarder)) if of == session => {
            *slot = Some((of, forwarder.clone()));
            return Ok((forwarder, None));
        }
        Some((of, forwarder)) => {
            platform::warn(&format!(
                "USB: session {of}'s forwarder outlived it; session {session} makes its own"
            ));
            Some(forwarder)
        }
        None => None,
    };
    match make(session) {
        Ok(forwarder) => {
            let forwarder = Arc::new(forwarder);
            *slot = Some((session, forwarder.clone()));
            Ok((forwarder, stale))
        }
        Err(e) => {
            platform::error(&format!("USB: no client for the host: {e}"));
            drop(slot);
            if let Some(stale) = stale {
                stale.end();
            }
            Err(HOST_FAILED)
        }
    }
}

/// Attaches `device`: its request id, or a code. The device is closed when it fails.
fn attach_in(
    slot: &Slot,
    session: impl FnOnce() -> Option<u64>,
    make: impl FnOnce(u64) -> Result<Forwarder, String>,
    device: Arc<dyn UsbDevice>,
    name: &str,
) -> i32 {
    // Out of the slot's lock: attaching sends and tells Java, which lists.
    let forwarder = match forwarder(slot, session, make) {
        Ok((forwarder, stale)) => {
            if let Some(stale) = stale {
                stale.end();
            }
            forwarder
        }
        Err(code) => {
            record_diagnostic(&format!("usb forwarder unavailable: {code}"));
            device.close();
            return code;
        }
    };
    match forwarder.attach(device.clone(), name) {
        Ok(request_id) => {
            platform::info(&format!(
                "USB: asked the host to attach {name} ({request_id})"
            ));
            request_id as i32
        }
        Err(e) => {
            device.close();
            platform::error(&format!("USB: {name} did not attach: {e}"));
            match e {
                AttachError::Ended | AttachError::Send(SendError::Stopped) => NO_STREAM,
                AttachError::Busy => BUSY,
                AttachError::Send(SendError::Unsupported) => UNSUPPORTED,
                AttachError::Invalid | AttachError::Send(_) => INVALID,
            }
        }
    }
}

fn current(slot: &Slot) -> Option<Arc<Forwarder>> {
    lock(slot).as_ref().map(|(_, forwarder)| forwarder.clone())
}

/// The session a device belongs to: the running stream, or that of the launch Java named with
/// `ahead`, which is the launch itself until its stream is up. None once that is over.
fn session_for(ahead: u64, launch: &Launch, running: impl FnOnce() -> Option<u64>) -> Option<u64> {
    if ahead == 0 {
        return running();
    }
    let (_, stream) = lock(launch).filter(|(of, _)| *of == ahead)?;
    Some(stream.unwrap_or(AHEAD | ahead))
}

/// What the PC calls the launch `ahead` ([`Forwarder::ahead`]).
pub fn start_name(ahead: u64) -> String {
    format!("{ahead:x}")
}

/// Attaches `device` to the running stream's host, or for the launch `ahead`; `make` builds the
/// forwarder the first time.
pub fn attach(
    ahead: u64,
    make: impl FnOnce(u64) -> Result<Forwarder, String>,
    device: Arc<dyn UsbDevice>,
    name: &str,
) -> i32 {
    nightjar_core::usb::warn_with(record_diagnostic);
    let session = || session_for(ahead, &LAUNCH, crate::engine::session_id);
    attach_in(&FORWARDER, session, make, device, name)
}

/// Stream `session` is up: it goes on with what its launch attached, and with what is still to come.
pub fn join(session: u64) {
    join_in(&FORWARDER, &LAUNCH, session, |message| {
        crate::engine::with_session(Err(SendError::Stopped), |s| s.send(message))
    });
}

fn join_in(
    slot: &Slot,
    launch: &Launch,
    session: u64,
    send: impl Fn(nightjar_core::control::ClientMessage) -> Result<(), SendError>
    + Send
    + Sync
    + 'static,
) {
    let mut slot = lock(slot);
    let mut launch = lock(launch);
    let Some((id, stream @ None)) = launch.as_mut() else {
        return;
    };
    *stream = Some(session);
    if let Some((of, forwarder)) = slot.as_mut().filter(|(of, _)| *of == AHEAD | *id) {
        *of = session;
        forwarder.join(send);
    }
}

/// `device`, given back while the PC was locked, is open again: the PC takes it now. Returns
/// `request_id` also when the attachment ended meanwhile, which [`list_json`] explains.
fn resume_in(slot: &Slot, request_id: i32, device: Arc<dyn UsbDevice>) -> i32 {
    match (current(slot), u32::try_from(request_id)) {
        (Some(forwarder), Ok(id)) => {
            forwarder.resume(id, device);
        }
        _ => device.close(),
    }
    request_id
}

/// The user detached it or unplugged it; false when it is not attached.
pub fn detach(request_id: u32) -> bool {
    current(&FORWARDER).is_some_and(|f| f.detach(request_id))
}

/// A USB message from the host, from the control stream.
pub fn on_message(message: UsbMessage) {
    match current(&FORWARDER) {
        Some(forwarder) => forwarder.on_message(message),
        // Nothing attached in this stream: the host has nothing to say about it.
        None => platform::warn(&format!(
            "USB: a message with nothing attached: {message:?}"
        )),
    }
}

/// Session `session` stopped: everything attached in it detaches. The next stream's
/// forwarder, should one be made already, stays.
pub fn end(session: u64) {
    end_in(&FORWARDER, &LAUNCH, session);
}

fn end_in(slot: &Slot, launch: &Launch, session: u64) {
    let forwarder = {
        let mut slot = lock(slot);
        lock(launch).take_if(|(id, stream)| stream.unwrap_or(AHEAD | *id) == session);
        match slot.take() {
            Some((of, forwarder)) if of == session => Some(forwarder),
            other => {
                *slot = other;
                None
            }
        }
    };
    if let Some(forwarder) = forwarder {
        forwarder.end();
    }
}

/// Every attachment of this stream, as `UsbForwarding.Attachment.parseList` reads it.
pub fn list_json() -> String {
    let attachments = current(&FORWARDER).map(|f| f.list()).unwrap_or_default();
    to_json(&attachments).to_string()
}

fn state_name(state: UsbState) -> &'static str {
    match state {
        UsbState::Attached => "attached",
        UsbState::Detached => "detached",
        UsbState::Refused => "refused",
        UsbState::Failed => "failed",
        UsbState::Waiting => "waiting",
    }
}

fn reason_name(reason: UsbReason) -> &'static str {
    match reason {
        UsbReason::None => "none",
        UsbReason::Permission => "permission",
        UsbReason::Disabled => "disabled",
        UsbReason::Limit => "limit",
        UsbReason::Driver => "driver",
        UsbReason::TunnelTimeout => "tunnel_timeout",
        UsbReason::DeviceError => "device_error",
        UsbReason::SessionEnd => "session_end",
        UsbReason::Locked => "locked",
        UsbReason::NetworkAdapter => "network_adapter",
        UsbReason::TooMany => "too_many",
        UsbReason::Restart => "restart",
    }
}

fn to_json(attachments: &[Attachment]) -> Value {
    let list = attachments
        .iter()
        .map(|a| {
            let mut entry = json!({
                "requestId": a.request_id,
                "busid": a.busid,
                "name": a.name,
                "vid": a.vid,
                "pid": a.pid,
            });
            let phase = match &a.phase {
                Phase::Asking => "asking",
                Phase::Waiting { reason } => {
                    entry["reason"] = json!(reason_name(*reason));
                    "waiting"
                }
                Phase::Ready => "ready",
                Phase::Opening => "opening",
                Phase::Attached => "attached",
                Phase::Ended {
                    state,
                    reason,
                    error,
                } => {
                    entry["state"] = json!(state_name(*state));
                    entry["reason"] = json!(reason_name(*reason));
                    if let Some(error) = error {
                        entry["error"] = json!(error);
                    }
                    "ended"
                }
            };
            entry["phase"] = json!(phase);
            entry
        })
        .collect();
    Value::Array(list)
}

/// Opens the device Java's `UsbDeviceConnection` has open at `path`; `fd` stays Java's.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn open(fd: i32, path: &str) -> Result<Arc<dyn UsbDevice>, String> {
    use nightjar_core::usb::usbfs::{UsbfsDevice, linux::Usbfs};
    let kernel = Usbfs::from_fd(fd).map_err(|e| format!("its descriptor did not copy: {e}"))?;
    Ok(Arc::new(UsbfsDevice::open(kernel, path)?))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn open(_: i32, _: &str) -> Result<Arc<dyn UsbDevice>, String> {
    Err("usbfs is Linux's".into())
}

/// Attaches the device Java's `UsbDeviceConnection` has open (`fd`, its node `path`) to the
/// stream's host: the request id, or a `USB_*` code. `ahead` names the launch it comes along with
/// ([`Java_com_limelight_nvstream_jni_NightjarJni_usbStartAhead`]); 0 without one.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbAttach(
    mut env: JNIEnv,
    _: JClass,
    fd: jint,
    path: JString,
    name: JString,
    address: JString,
    http_port: jint,
    https_port: jint,
    server_certificate_pem: JString,
    unique_id: JString,
    client_certificate_der: JByteArray,
    client_private_key_pkcs8: JByteArray,
    ahead: jlong,
) -> jint {
    let ahead = u64::try_from(ahead).unwrap_or(0);
    let bytes = |array: &JByteArray| crate::bridge::byte_array_vec(&env, array);
    let (certificate, key) = (
        bytes(&client_certificate_der),
        bytes(&client_private_key_pkcs8),
    );
    let endpoint = (|| {
        Some(crate::native_api::Endpoint {
            address: crate::string(&mut env, &address)?,
            http_port: u16::try_from(http_port).ok()?,
            https_port: u16::try_from(https_port).unwrap_or(0),
            server_certificate_pem: crate::string(&mut env, &server_certificate_pem)?,
            unique_id: crate::string(&mut env, &unique_id)?,
            client_certificate_der: certificate?,
            client_private_key_pkcs8: key?,
        })
    })();
    let (Some(endpoint), Some(path), Some(name)) = (
        endpoint,
        crate::string(&mut env, &path),
        crate::string(&mut env, &name),
    ) else {
        platform::error("USB: usbAttach without its host or device");
        return INVALID;
    };
    // Register the diagnostic hook before opening usbfs so open/claim diagnostics are captured on the first attach.
    nightjar_core::usb::warn_with(record_diagnostic);
    let device = match open(fd, &path) {
        Ok(device) => device,
        Err(e) => {
            record_diagnostic(&format!("USB: {path} did not open: {e}"));
            platform::error(&format!("USB: {name} at {path} did not open: {e}"));
            return DEVICE_FAILED;
        }
    };
    let make = move |session| {
        let host = crate::native_api::client(&endpoint).map_err(|e| e.to_string())?;
        let host = std::sync::Arc::new(host);
        let send = |message| {
            crate::engine::with_session(Err(nightjar_core::control::SendError::Stopped), |s| {
                s.send(message)
            })
        };
        let changed = || {
            if let Some(bridge) = crate::bridge::get() {
                bridge.post(bridge.m.usb_changed, &[]);
            }
        };
        Ok(match session & AHEAD {
            0 => Forwarder::for_host(host, send, changed),
            _ => Forwarder::ahead(host, start_name(ahead), changed),
        })
    };
    attach(ahead, make, device, &name)
}

/// Devices come along with the launch `ahead`, which the PC is about to be asked for.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbStartAhead(
    _: JNIEnv,
    _: JClass,
    ahead: jlong,
) {
    if let Ok(ahead @ 1..) = u64::try_from(ahead) {
        *lock(&LAUNCH) = Some((ahead, None));
    }
}

/// The launch `ahead` ended without a stream: what was attached for it goes back.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbEndAhead(
    _: JNIEnv,
    _: JClass,
    ahead: jlong,
) {
    if let Ok(ahead @ 1..) = u64::try_from(ahead) {
        end(AHEAD | ahead);
    }
}

/// Goes on with the attachment `request_id`, whose device Java has open again (`fd`, its node
/// `path`): the request id, or a `USB_*` code.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbResume(
    mut env: JNIEnv,
    _: JClass,
    request_id: jint,
    fd: jint,
    path: JString,
) -> jint {
    let Some(path) = crate::string(&mut env, &path) else {
        platform::error("USB: usbResume without its device");
        return INVALID;
    };
    match open(fd, &path) {
        Ok(device) => resume_in(&FORWARDER, request_id, device),
        Err(e) => {
            record_diagnostic(&format!("USB: {path} did not open again: {e}"));
            DEVICE_FAILED
        }
    }
}

/// Detaches an attachment `usbAttach` made; false when it is not attached.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbDetach(
    _: JNIEnv,
    _: JClass,
    request_id: jint,
) -> jboolean {
    crate::jbool(u32::try_from(request_id).is_ok_and(detach))
}

/// This stream's attachments as JSON, oldest first: `[]` without any.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbList(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    match env.new_string(list_json()) {
        Ok(list) => list.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Recent USB forwarding diagnostics (newline-separated, empty when none).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_usbDiagnostics(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    match env.new_string(diagnostics_text()) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::control::ClientMessage;
    use nightjar_core::usb::Blocking;
    use nightjar_core::usb::fake::FakeDevice;

    fn sent_to(log: Arc<Mutex<Vec<UsbMessage>>>, refuse: Option<SendError>) -> Forwarder {
        Forwarder::new(
            move |message| {
                if let Some(e) = refuse {
                    return Err(e);
                }
                match message {
                    ClientMessage::Usb(message) => log.lock().unwrap().push(message),
                    other => panic!("sent {other:?}"),
                }
                Ok(())
            },
            |_| Err("no tunnel in this test".into()),
            || {},
        )
    }

    fn device(busid: &str) -> (FakeDevice, Arc<dyn UsbDevice>) {
        let fake = FakeDevice::new(busid);
        (fake.clone(), Arc::new(Blocking::new(fake)))
    }

    static NONE: Launch = Mutex::new(None);

    fn in_stream_1() -> Option<u64> {
        Some(1)
    }

    fn no_stream() -> Option<u64> {
        None
    }

    #[test]
    fn whether_a_stream_runs_is_asked_under_the_slots_lock() {
        // Asked before the lock, a stream that stopped meanwhile left its forwarder behind.
        let slot = Mutex::new(None);
        let log = Arc::new(Mutex::new(Vec::new()));
        let (_, device) = device("1-5");
        let session = || {
            assert!(slot.try_lock().is_err(), "asked out of the lock");
            Some(1)
        };
        let id = attach_in(
            &slot,
            session,
            |_| Ok(sent_to(log.clone(), None)),
            device,
            "Pad",
        );
        assert_eq!(id, 1);
    }

    #[test]
    fn the_last_streams_forwarder_is_never_reused_or_ended_by_its_stop_late() {
        let slot = Mutex::new(None);
        let old_log = Arc::new(Mutex::new(Vec::new()));
        let (_, first) = device("1-5");
        attach_in(
            &slot,
            in_stream_1,
            |_| Ok(sent_to(old_log.clone(), None)),
            first,
            "Pad",
        );
        let old = current(&slot).unwrap();

        // Stream 1's forwarder is still there when stream 2 attaches: stream 2 makes its own
        // and the old one ends, rather than tunnel to stream 1's host.
        let new_log = Arc::new(Mutex::new(Vec::new()));
        let (_, second) = device("1-6");
        let made = std::cell::Cell::new(false);
        let id = attach_in(
            &slot,
            || Some(2),
            |_| {
                made.set(true);
                Ok(sent_to(new_log.clone(), None))
            },
            second,
            "Key",
        );
        assert_eq!(id, 1, "a new forwarder counts from 1");
        assert!(made.get());
        assert_eq!(old_log.lock().unwrap().len(), 1);
        assert_eq!(new_log.lock().unwrap().len(), 1);
        assert_eq!(to_json(&old.list())[0]["phase"], "ended");
        let new = current(&slot).unwrap();
        assert!(!Arc::ptr_eq(&old, &new));

        // Stream 1's stop, late, leaves stream 2's forwarder alone; stream 2's ends it.
        end_in(&slot, &NONE, 1);
        assert!(current(&slot).is_some_and(|f| Arc::ptr_eq(&f, &new)));
        assert_eq!(to_json(&new.list())[0]["phase"], "asking");
        end_in(&slot, &NONE, 2);
        assert!(current(&slot).is_none());
        assert_eq!(to_json(&new.list())[0]["phase"], "ended");
    }

    #[test]
    fn a_stream_goes_on_with_what_its_launch_attached() {
        let (slot, launch): (Slot, Launch) = (Mutex::new(None), Mutex::new(Some((7, None))));
        let before = Arc::new(Mutex::new(Vec::new()));
        let session = |running: Option<u64>| session_for(7, &launch, move || running);
        let made = |_| Ok(sent_to(before.clone(), None));
        // An earlier stream may still be stopping: this launch is not its business.
        assert_eq!(session(Some(1)), Some(AHEAD | 7));
        let (_, wheel) = device("1-5");
        attach_in(&slot, || session(None), made, wheel, "Wheel");
        let forwarder = current(&slot).unwrap();
        end_in(&slot, &launch, 1);

        let stream = Arc::new(Mutex::new(Vec::new()));
        let log = stream.clone();
        join_in(&slot, &launch, 2, move |message| {
            log.lock().unwrap().push(message);
            Ok(())
        });
        // One more, asked for before the stream was up, and the launch that ends late.
        let (_, stick) = device("1-6");
        attach_in(&slot, || session(Some(2)), made, stick, "Stick");
        end_in(&slot, &launch, AHEAD | 7);
        assert!(Arc::ptr_eq(&forwarder, &current(&slot).unwrap()));
        assert_eq!(before.lock().unwrap().len(), 1);
        assert_eq!(stream.lock().unwrap().len(), 1);
        end_in(&slot, &launch, 2);
        assert!(forwarder.is_ended());

        // Another launch gets its own, which ends with it when no stream comes.
        *lock(&launch) = Some((8, None));
        let own = || session_for(8, &launch, || None);
        assert_eq!(own(), Some(AHEAD | 8));
        let (fake, pedals) = device("1-7");
        attach_in(&slot, own, made, pedals, "Pedals");
        end_in(&slot, &launch, AHEAD | 8);
        assert!(current(&slot).is_none());
        assert_eq!(fake.closes(), 1);
        assert_eq!(own(), None, "what is still on its way for it stays here");
    }

    /// A device Android asked about for longer than the launch waits: nothing was attached when
    /// the stream came up.
    #[test]
    fn a_device_that_arrives_late_is_the_running_streams() {
        let (slot, launch): (Slot, Launch) = (Mutex::new(None), Mutex::new(Some((7, None))));
        join_in(&slot, &launch, 2, |_| panic!("nothing to hand over"));
        let log = Arc::new(Mutex::new(Vec::new()));
        let made_for = std::cell::Cell::new(0);
        let session = || session_for(7, &launch, || Some(2));
        let (fake, wheel) = device("1-5");
        let make = |session| {
            made_for.set(session);
            Ok(sent_to(log.clone(), None))
        };
        assert_eq!(attach_in(&slot, session, make, wheel, "Wheel"), 1);
        assert_eq!(made_for.get(), 2, "it goes over the stream");
        assert!(current(&slot).is_some_and(|f| f.detach(1)));
        assert!(matches!(
            log.lock().unwrap()[..],
            [
                UsbMessage::AttachRequest { .. },
                UsbMessage::Detach { request_id: 1 }
            ]
        ));
        assert_eq!(fake.closes(), 1);

        // It ends with the stream, and nothing starts for a launch that is over.
        let forwarder = current(&slot).unwrap();
        end_in(&slot, &launch, 2);
        assert!(forwarder.is_ended());
        assert_eq!(session_for(7, &launch, || None), None);
    }

    #[test]
    fn without_a_stream_nothing_attaches_and_the_device_closes() {
        let slot = Mutex::new(None);
        let (fake, device) = device("1-5");
        let made = std::cell::Cell::new(false);
        let code = attach_in(
            &slot,
            no_stream,
            |_| {
                made.set(true);
                Err("unused".into())
            },
            device,
            "Pad",
        );
        assert_eq!(code, NO_STREAM);
        assert!(!made.get());
        assert_eq!(fake.closes(), 1);
        assert!(lock(&slot).is_none());
    }

    #[test]
    fn attaching_asks_the_host_once_per_device_on_one_forwarder() {
        let slot = Mutex::new(None);
        let log = Arc::new(Mutex::new(Vec::new()));
        let (_, first) = device("1-5");
        let id = attach_in(
            &slot,
            in_stream_1,
            |_| Ok(sent_to(log.clone(), None)),
            first,
            "Pad",
        );
        assert_eq!(id, 1);
        assert!(matches!(
            log.lock().unwrap()[..],
            [UsbMessage::AttachRequest { request_id: 1, ref busid, .. }] if busid == "1-5"
        ));
        // The same device again is busy, and a second forwarder is never made.
        let (fake, again) = device("1-5");
        let code = attach_in(&slot, in_stream_1, |_| panic!("made twice"), again, "Pad");
        assert_eq!((code, fake.closes()), (BUSY, 1));
        let (_, other) = device("1-6");
        assert_eq!(
            attach_in(&slot, in_stream_1, |_| panic!("made twice"), other, "Key"),
            2
        );

        let listed = to_json(&current(&slot).unwrap().list());
        assert_eq!(listed[0]["requestId"], 1);
        assert_eq!(listed[0]["busid"], "1-5");
        assert_eq!(listed[0]["phase"], "asking");
        assert_eq!(listed[1]["name"], "Key");

        // The stream ends: both end, and the next stream makes its own.
        let forwarder = current(&slot).unwrap();
        end_in(&slot, &NONE, 1);
        assert!(lock(&slot).is_none());
        let ended = to_json(&forwarder.list());
        assert_eq!(ended[0]["phase"], "ended");
        assert_eq!(ended[0]["state"], "detached");
        assert_eq!(ended[0]["reason"], "session_end");
        assert!(ended[0].get("error").is_none());
    }

    #[test]
    fn a_host_without_usb_forwarding_says_so_and_the_device_closes() {
        let slot = Mutex::new(None);
        let log = Arc::new(Mutex::new(Vec::new()));
        let (fake, device) = device("1-5");
        let make = |_| Ok(sent_to(log.clone(), Some(SendError::Unsupported)));
        assert_eq!(
            attach_in(&slot, in_stream_1, make, device, "Pad"),
            UNSUPPORTED
        );
        assert_eq!(fake.closes(), 1);
        assert!(current(&slot).unwrap().list().is_empty());

        let slot = Mutex::new(None);
        let (fake, device) = self::device("2-1");
        assert_eq!(
            attach_in(
                &slot,
                in_stream_1,
                |_| Err("bad certificate".into()),
                device,
                "Pad"
            ),
            HOST_FAILED
        );
        assert_eq!(fake.closes(), 1);
        assert!(lock(&slot).is_none());
    }

    #[test]
    fn a_refused_attachment_lists_its_reason() {
        let slot = Mutex::new(None);
        let log = Arc::new(Mutex::new(Vec::new()));
        let (fake, device) = device("1-5");
        let id = attach_in(
            &slot,
            in_stream_1,
            |_| Ok(sent_to(log.clone(), None)),
            device,
            "Pad",
        );
        let forwarder = current(&slot).unwrap();
        forwarder.on_message(UsbMessage::Status {
            request_id: id as u32,
            state: UsbState::Refused,
            reason: UsbReason::Permission,
        });
        let listed = to_json(&forwarder.list());
        assert_eq!(listed[0]["phase"], "ended");
        assert_eq!(listed[0]["state"], "refused");
        assert_eq!(listed[0]["reason"], "permission");
        assert_eq!(fake.closes(), 1);
    }

    #[test]
    fn a_device_that_waited_for_the_sign_in_is_listed_ready_and_goes_on() {
        let slot = Mutex::new(None);
        let log = Arc::new(Mutex::new(Vec::new()));
        let (fake, waiting) = device("1-5");
        let make = |_| Ok(sent_to(log.clone(), None));
        let id = attach_in(&slot, in_stream_1, make, waiting, "Pad");
        let forwarder = current(&slot).unwrap();
        let phase = || to_json(&forwarder.list())[0]["phase"].clone();
        let request_id = id as u32;
        forwarder.on_message(UsbMessage::Status {
            request_id,
            state: UsbState::Waiting,
            reason: UsbReason::Locked,
        });
        assert_eq!((phase(), fake.closes()), ("waiting".into(), 1));
        forwarder.on_message(UsbMessage::TunnelReady {
            request_id,
            token: [7; 16],
        });
        assert_eq!(phase(), "ready");
        // Its tunnel does not open in this test, so the attachment ends with why.
        let (again, opened) = device("1-5");
        assert_eq!(resume_in(&slot, id, opened), id);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while phase() != "ended" || again.closes() == 0 {
            assert!(std::time::Instant::now() < until, "still {}", phase());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Too late, or no stream any more: it is closed and the list says the rest.
        for slot in [&slot, &Mutex::new(None)] {
            let (late, opened) = device("1-5");
            assert_eq!(resume_in(slot, id, opened), id);
            assert_eq!(late.closes(), 1);
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    #[test]
    fn off_linux_a_descriptor_does_not_open() {
        assert!(open(3, "/dev/bus/usb/001/005").is_err());
    }

    #[test]
    fn diagnostics_ring_caps_at_max_and_keeps_newest_lines() {
        {
            DIAGNOSTICS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
        }
        for i in 0..(MAX_DIAGNOSTICS + 5) {
            record_diagnostic(&format!("usb usbfs diag {i}"));
        }
        let text = diagnostics_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), MAX_DIAGNOSTICS);
        assert_eq!(lines[0], "usb usbfs diag 5");
        assert_eq!(
            lines[MAX_DIAGNOSTICS - 1],
            format!("usb usbfs diag {}", MAX_DIAGNOSTICS + 4)
        );
    }
}
