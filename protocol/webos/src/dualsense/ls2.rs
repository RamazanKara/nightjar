//! Runtime-loaded Luna bus client (`libluna-service2.so.3` + `libglib-2.0.so.0`) for sending
//! Bluetooth HID output reports through webOS's `com.webos.service.bluetooth2/hid/internal/sendData`
//! without root privileges or spawning subprocesses.
//!
//! Always registers anonymously (`LSRegister(NULL, ...)`) so Nightjar never claims its own app ID
//! on Luna and can never collide with webOS 4 Legacy NDL v1 video startup or a second controller.
//!
//! Ported from Punktfunk `client-webos` (`src/platform/webos/ls2.rs`, Copyright (c) 2026 unom -
//! Enrico Bühler, MIT OR Apache-2.0) and Aurora TV (`dualsense_audio.c`, GuiDev1994/aurora-tv,
//! GPL-3.0), changed by Rubylight, 2027-01-02: uses `libloading` runtime symbol lookup, always
//! registers anonymously without claiming the app's service name, isolates per-probe replies,
//! caps in-flight requests and stops after 3 consecutive refusals, and scrubs Bluetooth MAC
//! addresses before logging.

use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;

/// Public-group webOS Bluetooth HID output method reachable from Developer Mode app jails.
pub const BT_SEND_DATA_URI: &CStr = c"luna://com.webos.service.bluetooth2/hid/internal/sendData";
/// Maximum unacknowledged `sendData` calls allowed in flight on one bus.
pub const MAX_INFLIGHT: u32 = 8;
/// Consecutive service refusals before turning Luna off for this pad until reconnect.
pub const FAIL_STREAK_LIMIT: u32 = 3;
/// Maximum time the bus may stay full without accepting a report before turning Luna off.
pub const STALL_LIMIT: Duration = Duration::from_secs(1);
/// Maximum time an attach-time probe waits for a reply.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// Oversized `LSError` buffer so newer webOS libraries never write past it.
#[repr(C)]
struct LsError {
    error_code: c_int,
    message: *mut c_char,
    _rest: [usize; 14],
}

impl Default for LsError {
    fn default() -> Self {
        Self {
            error_code: 0,
            message: std::ptr::null_mut(),
            _rest: [0; 14],
        }
    }
}

type Handle = *mut c_void;
type Message = *mut c_void;
type Token = c_ulong;
type Filter = unsafe extern "C" fn(Handle, Message, *mut c_void) -> bool;

#[derive(Clone, Copy)]
struct ApiFns {
    error_init: unsafe extern "C" fn(*mut LsError),
    error_free: unsafe extern "C" fn(*mut LsError),
    register: unsafe extern "C" fn(*const c_char, *mut Handle, *mut LsError) -> bool,
    unregister: unsafe extern "C" fn(Handle, *mut LsError) -> bool,
    context_attach: unsafe extern "C" fn(Handle, *mut c_void, *mut LsError) -> bool,
    call_one_reply: unsafe extern "C" fn(
        Handle,
        *const c_char,
        *const c_char,
        Filter,
        *mut c_void,
        *mut Token,
        *mut LsError,
    ) -> bool,
    message_payload: unsafe extern "C" fn(Message) -> *const c_char,
    context_new: unsafe extern "C" fn() -> *mut c_void,
    context_iteration: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    context_unref: unsafe extern "C" fn(*mut c_void),
}

struct LoadedApi {
    _ls2: Library,
    _glib: Library,
    fns: ApiFns,
}

// SAFETY: loaded function pointers and libraries live for the process lifetime and are only
// invoked per `LunaBus` thread contract.
unsafe impl Send for LoadedApi {}
unsafe impl Sync for LoadedApi {}

fn open_first(names: &[&str]) -> Result<Library, String> {
    let mut last = String::from("not found");
    for name in names {
        // SAFETY: loading system shared libraries executes only their own initialisers.
        match unsafe { Library::new(name) } {
            Ok(lib) => return Ok(lib),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

fn api() -> Result<ApiFns, String> {
    static API: OnceLock<Result<LoadedApi, String>> = OnceLock::new();
    API.get_or_init(|| {
        let ls2 = open_first(&["libluna-service2.so.3", "libluna-service2.so"])
            .map_err(|e| format!("libluna-service2 unavailable: {e}"))?;
        let glib = open_first(&["libglib-2.0.so.0", "libglib-2.0.so"])
            .map_err(|e| format!("libglib-2.0 unavailable: {e}"))?;
        // SAFETY: standard webOS libluna-service2 and GLib C ABI signatures.
        unsafe {
            let error_init = *ls2
                .get(b"LSErrorInit\0")
                .map_err(|e| format!("LSErrorInit missing: {e}"))?;
            let error_free = *ls2
                .get(b"LSErrorFree\0")
                .map_err(|e| format!("LSErrorFree missing: {e}"))?;
            let register = *ls2
                .get(b"LSRegister\0")
                .map_err(|e| format!("LSRegister missing: {e}"))?;
            let unregister = *ls2
                .get(b"LSUnregister\0")
                .map_err(|e| format!("LSUnregister missing: {e}"))?;
            let context_attach = *ls2
                .get(b"LSGmainContextAttach\0")
                .map_err(|e| format!("LSGmainContextAttach missing: {e}"))?;
            let call_one_reply = *ls2
                .get(b"LSCallOneReply\0")
                .map_err(|e| format!("LSCallOneReply missing: {e}"))?;
            let message_payload = *ls2
                .get(b"LSMessageGetPayload\0")
                .map_err(|e| format!("LSMessageGetPayload missing: {e}"))?;
            let context_new = *glib
                .get(b"g_main_context_new\0")
                .map_err(|e| format!("g_main_context_new missing: {e}"))?;
            let context_iteration = *glib
                .get(b"g_main_context_iteration\0")
                .map_err(|e| format!("g_main_context_iteration missing: {e}"))?;
            let context_unref = *glib
                .get(b"g_main_context_unref\0")
                .map_err(|e| format!("g_main_context_unref missing: {e}"))?;
            Ok(LoadedApi {
                _ls2: ls2,
                _glib: glib,
                fns: ApiFns {
                    error_init,
                    error_free,
                    register,
                    unregister,
                    context_attach,
                    call_one_reply,
                    message_payload,
                    context_new,
                    context_iteration,
                    context_unref,
                },
            })
        }
    })
    .as_ref()
    .map(|loaded| loaded.fns)
    .map_err(Clone::clone)
}

fn describe_error(err: &LsError) -> String {
    if err.message.is_null() {
        format!("code {}", err.error_code)
    } else {
        // SAFETY: LS2 owns `message` until `LSErrorFree`.
        let msg = unsafe { CStr::from_ptr(err.message) }.to_string_lossy();
        format!("{} (code {})", scrub_macs(&msg), err.error_code)
    }
}

/// Scrubs Bluetooth MAC addresses (`aa:bb:cc:dd:ee:ff`, `aa-bb-cc-dd-ee-ff`, and echoed JSON
/// `"address":"..."` values) from Luna error text so controller addresses never appear in logs.
pub fn scrub_macs(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        // Scrub echoed JSON `"address": "..."` value regardless of separator format.
        if bytes[i..].starts_with(b"\"address\"") {
            let key_end = i + "\"address\"".len();
            let mut j = key_end;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b':') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                let val_start = j + 1;
                if let Some(rel_end) = bytes[val_start..].iter().position(|&b| b == b'"') {
                    out.push_str(&text[i..=j]);
                    out.push_str("<mac>\"");
                    i = val_start + rel_end + 1;
                    continue;
                }
            }
        }
        // Scrub standalone 6-octet `xx:xx:xx:xx:xx:xx` or `xx-xx-xx-xx-xx-xx` addresses.
        if i + 17 <= bytes.len() && is_mac_at(bytes, i) {
            out.push_str("<mac>");
            i += 17;
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_mac_at(bytes: &[u8], start: usize) -> bool {
    if start > 0 && bytes[start - 1].is_ascii_hexdigit() {
        return false;
    }
    if start + 17 < bytes.len() && bytes[start + 17].is_ascii_hexdigit() {
        return false;
    }
    let sep = bytes[start + 2];
    if sep != b':' && sep != b'-' {
        return false;
    }
    for octet in 0..6 {
        let base = start + octet * 3;
        if !bytes[base].is_ascii_hexdigit() || !bytes[base + 1].is_ascii_hexdigit() {
            return false;
        }
        if octet < 5 && bytes[base + 2] != sep {
            return false;
        }
    }
    true
}

/// Parses `"returnValue": true` from a Luna JSON reply, tolerating spaces around `:`.
pub fn reply_is_ok(payload: &str) -> bool {
    let Some((_, after)) = payload.split_once("\"returnValue\"") else {
        return false;
    };
    let trimmed = after.trim_start_matches([' ', '\t', ':']);
    trimmed.starts_with("true")
}

/// Whether a Luna reply reports error code 106 ("Device with supplied address is not available").
pub fn reply_is_device_unavailable(payload: &str) -> bool {
    let Some((_, after)) = payload.split_once("\"errorCode\"") else {
        return false;
    };
    let trimmed = after.trim_start_matches([' ', '\t', ':']);
    trimmed.starts_with("106")
        && trimmed[3..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_digit())
}

/// Formats `{"address":"aa:bb:cc:dd:ee:ff","reportData":[n,...]}` into `out` without extra
/// allocations. Strict schema: no `reportId` field.
pub fn format_send_data_payload(address: &str, report: &[u8], out: &mut Vec<u8>) {
    use std::io::Write;
    out.clear();
    let _ = write!(out, "{{\"address\":\"{address}\",\"reportData\":[");
    for (i, &byte) in report.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        if byte >= 100 {
            out.push(b'0' + byte / 100);
        }
        if byte >= 10 {
            out.push(b'0' + (byte / 10) % 10);
        }
        out.push(b'0' + byte % 10);
    }
    out.extend_from_slice(b"]}\0");
}

struct ReplyState {
    message_payload: unsafe extern "C" fn(Message) -> *const c_char,
    inflight: AtomicU32,
    ok_count: AtomicU32,
    fail_count: AtomicU32,
    unavailable: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl ReplyState {
    fn new(message_payload: unsafe extern "C" fn(Message) -> *const c_char) -> Self {
        Self {
            message_payload,
            inflight: AtomicU32::new(0),
            ok_count: AtomicU32::new(0),
            fail_count: AtomicU32::new(0),
            unavailable: AtomicBool::new(false),
            last_error: Mutex::new(None),
        }
    }
}

/// Dedicated per-probe reply slot so a timed-out probe's late reply can never contaminate a
/// subsequent probe on the same `LunaBus`.
struct ProbeSlot {
    message_payload: unsafe extern "C" fn(Message) -> *const c_char,
    bus_inflight: *const AtomicU32,
    done: AtomicBool,
    ok: AtomicBool,
    error: Mutex<Option<String>>,
}

// SAFETY: `ProbeSlot` is owned by `LunaBus` inside `probe_slots: Vec<Box<ProbeSlot>>` which lives
// until after `LSUnregister` in `LunaBus::drop`, and `bus_inflight` points into `LunaBus::state`
// which also lives until after `LSUnregister`.
unsafe impl Send for ProbeSlot {}

fn read_payload(
    message_payload: unsafe extern "C" fn(Message) -> *const c_char,
    reply: Message,
) -> String {
    // SAFETY: `reply` is valid for the duration of the LS2 callback.
    let raw = unsafe { message_payload(reply) };
    if raw.is_null() {
        "(no payload)".into()
    } else {
        // SAFETY: LS2 guarantees a NUL-terminated JSON string for the callback.
        unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .into_owned()
    }
}

unsafe extern "C" fn on_reply(_sh: Handle, reply: Message, ctx: *mut c_void) -> bool {
    // SAFETY: `ctx` points into `LunaBus::state`, kept alive until after `LSUnregister`.
    let state = unsafe { &*ctx.cast::<ReplyState>() };
    state.inflight.fetch_sub(1, Ordering::AcqRel);
    let text = read_payload(state.message_payload, reply);
    if reply_is_ok(&text) {
        state.ok_count.fetch_add(1, Ordering::AcqRel);
    } else {
        state.fail_count.fetch_add(1, Ordering::AcqRel);
        if reply_is_device_unavailable(&text) {
            state.unavailable.store(true, Ordering::Release);
        }
        let scrubbed = scrub_macs(&text);
        let mut last = state.last_error.lock().unwrap_or_else(|p| p.into_inner());
        *last = Some(scrubbed);
    }
    true
}

unsafe extern "C" fn on_probe_reply(_sh: Handle, reply: Message, ctx: *mut c_void) -> bool {
    // SAFETY: `ctx` points into a `Box<ProbeSlot>` owned by `LunaBus::probe_slots`, kept alive
    // until after `LSUnregister` in `Drop`.
    let slot = unsafe { &*ctx.cast::<ProbeSlot>() };
    // SAFETY: `bus_inflight` points into `LunaBus::state`, kept alive until after `LSUnregister`.
    unsafe { &*slot.bus_inflight }.fetch_sub(1, Ordering::AcqRel);
    let text = read_payload(slot.message_payload, reply);
    if reply_is_ok(&text) {
        slot.ok.store(true, Ordering::Release);
    } else {
        let scrubbed = scrub_macs(&text);
        let mut err = slot.error.lock().unwrap_or_else(|p| p.into_inner());
        *err = Some(scrubbed);
    }
    slot.done.store(true, Ordering::Release);
    true
}

/// Outcome of one Bluetooth HID report transmission attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    Busy,
    Failed,
}

/// One Luna bus handle with its own private `GMainContext` (never made thread-default), owned by a
/// single Bluetooth DualSense worker thread at a time.
pub struct LunaBus {
    handle: Handle,
    context: *mut c_void,
    api: ApiFns,
    state: Box<ReplyState>,
    probe_slots: Vec<Pin<Box<ProbeSlot>>>,
    seen_ok: u32,
    seen_fail: u32,
    fail_streak: u32,
    busy_since: Option<Instant>,
    payload_buf: Vec<u8>,
}

// SAFETY: `LunaBus` owns its private `LSHandle` and `GMainContext` exclusively, never binds the
// context as a thread-default, and only calls GLib/LS2 functions under `&mut self` or `Drop`.
unsafe impl Send for LunaBus {}

impl LunaBus {
    /// Opens a private `GMainContext` and registers an anonymous Luna client handle
    /// (`LSRegister(NULL, ...)`). Never claims `crate::APP_ID`, so webOS 4 Legacy NDL v1 video
    /// startup and multi-controller sessions can never collide on the app's service name.
    pub fn open() -> Result<Self, String> {
        let api = api()?;
        Self::open_with_api(api)
    }

    fn open_with_api(api: ApiFns) -> Result<Self, String> {
        let mut err = LsError::default();
        let mut handle: Handle = std::ptr::null_mut();

        // Always register anonymously (`NULL` name): outgoing-only client calls inherit the app's
        // public ACG permissions without claiming `crate::APP_ID` on the bus.
        // SAFETY: live locals and `NULL` name per `LSRegister` C ABI.
        let ok = unsafe {
            (api.error_init)(&mut err);
            (api.register)(std::ptr::null(), &mut handle, &mut err)
        };
        if !ok || handle.is_null() {
            let msg = describe_error(&err);
            // SAFETY: `err` initialised above.
            unsafe { (api.error_free)(&mut err) };
            return Err(format!("LSRegister(NULL) failed: {msg}"));
        }
        // SAFETY: `err` initialised above.
        unsafe { (api.error_free)(&mut err) };

        // SAFETY: creating a private GLib main context for this worker thread.
        let context = unsafe { (api.context_new)() };
        if context.is_null() {
            // SAFETY: `handle` was registered above.
            unsafe {
                (api.error_init)(&mut err);
                (api.unregister)(handle, &mut err);
                (api.error_free)(&mut err);
            }
            return Err("g_main_context_new returned null".into());
        }
        // SAFETY: attaching live `handle` to live `context`.
        let attached = unsafe {
            (api.error_init)(&mut err);
            (api.context_attach)(handle, context, &mut err)
        };
        if !attached {
            let msg = describe_error(&err);
            // SAFETY: releasing `err`, `handle` and `context` on failure.
            unsafe {
                (api.error_free)(&mut err);
                (api.error_init)(&mut err);
                (api.unregister)(handle, &mut err);
                (api.error_free)(&mut err);
                (api.context_unref)(context);
            }
            return Err(format!("LSGmainContextAttach failed: {msg}"));
        }
        // SAFETY: `err` initialised above.
        unsafe { (api.error_free)(&mut err) };

        Ok(Self {
            handle,
            context,
            api,
            state: Box::new(ReplyState::new(api.message_payload)),
            probe_slots: Vec::new(),
            seen_ok: 0,
            seen_fail: 0,
            fail_streak: 0,
            busy_since: None,
            payload_buf: Vec::with_capacity(2048),
        })
    }

    /// Dispatches any replies that have arrived without blocking.
    pub fn pump(&self) {
        // SAFETY: `self.context` is live and owned by this thread.
        while unsafe { (self.api.context_iteration)(self.context, 0) } != 0 {}
    }

    /// Sends one isolated probe report and waits up to `timeout` (checking `stop`) for its own
    /// reply. A late reply from an earlier timed-out probe can never affect a later probe.
    pub fn probe_with_timeout(
        &mut self,
        address: &str,
        report: &[u8],
        timeout: Duration,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        if stop.load(Ordering::Acquire) {
            return Err("stopped".into());
        }
        let slot = Box::pin(ProbeSlot {
            message_payload: self.api.message_payload,
            bus_inflight: &self.state.inflight as *const AtomicU32,
            done: AtomicBool::new(false),
            ok: AtomicBool::new(false),
            error: Mutex::new(None),
        });
        let slot_ptr = std::ptr::from_ref(slot.as_ref().get_ref())
            .cast_mut()
            .cast();
        self.probe_slots.push(slot);
        if let Err(e) = self.submit_with_callback(address, report, on_probe_reply, slot_ptr) {
            self.probe_slots.pop();
            return Err(e);
        }
        let idx = self.probe_slots.len() - 1;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if stop.load(Ordering::Acquire) {
                return Err("stopped".into());
            }
            self.pump();
            if self.probe_slots[idx].done.load(Ordering::Acquire) {
                let ok = self.probe_slots[idx].ok.load(Ordering::Acquire);
                if ok {
                    return Ok(());
                }
                let err = self.probe_slots[idx]
                    .error
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                    .unwrap_or_else(|| "refused".into());
                return Err(format!("bluetooth service refused probe: {err}"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Err("bluetooth service did not answer probe".into())
    }

    /// Sends one isolated probe report with the default [`PROBE_TIMEOUT`].
    pub fn probe(&mut self, address: &str, report: &[u8], stop: &AtomicBool) -> Result<(), String> {
        self.probe_with_timeout(address, report, PROBE_TIMEOUT, stop)
    }

    /// Checks asynchronous replies; returns `Err(summary)` if the device disappeared (error 106)
    /// or refused [`FAIL_STREAK_LIMIT`] reports in a row.
    pub fn check_replies(&mut self) -> Result<(), String> {
        self.pump();
        let ok = self.state.ok_count.load(Ordering::Acquire);
        let fail = self.state.fail_count.load(Ordering::Acquire);
        let inflight = self.state.inflight.load(Ordering::Acquire);

        if self.state.unavailable.load(Ordering::Acquire) {
            let detail = self
                .state
                .last_error
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .unwrap_or_default();
            return Err(format!(
                "device unavailable error 106 (ok {ok}, err {fail}, inflight {inflight}, detail: {detail})"
            ));
        }

        if fail != self.seen_fail {
            if ok == self.seen_ok {
                self.fail_streak = self.fail_streak.saturating_add(fail - self.seen_fail);
            } else {
                self.fail_streak = fail - self.seen_fail;
            }
            self.seen_ok = ok;
            self.seen_fail = fail;
        } else if ok != self.seen_ok {
            self.fail_streak = 0;
            self.seen_ok = ok;
        }
        if self.fail_streak >= FAIL_STREAK_LIMIT {
            let detail = self
                .state
                .last_error
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .unwrap_or_default();
            return Err(format!(
                "{} consecutive refusals (ok {ok}, err {fail}, inflight {inflight}, last: {detail})",
                self.fail_streak
            ));
        }
        Ok(())
    }

    /// Submits one Bluetooth HID output report asynchronously. After [`FAIL_STREAK_LIMIT`]
    /// consecutive failures (or error 106 / stall), logs one diagnostic line (no MAC address) and
    /// returns [`SendOutcome::Failed`] so the caller turns Luna off until reconnect.
    pub fn send(&mut self, slot: u8, address: &str, report: &[u8]) -> SendOutcome {
        if let Err(why) = self.check_replies() {
            crate::logf!("dualsense pad {slot}: Bluetooth service stopped ({why})");
            return SendOutcome::Failed;
        }
        let inflight = self.state.inflight.load(Ordering::Acquire);
        if inflight >= MAX_INFLIGHT {
            let now = Instant::now();
            let since = *self.busy_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= STALL_LIMIT {
                let ok = self.state.ok_count.load(Ordering::Acquire);
                let fail = self.state.fail_count.load(Ordering::Acquire);
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth service stalled (ok {ok}, err {fail}, inflight {inflight})"
                );
                return SendOutcome::Failed;
            }
            return SendOutcome::Busy;
        }
        self.busy_since = None;
        let state_ptr = std::ptr::from_ref(self.state.as_ref()).cast_mut().cast();
        match self.submit_with_callback(address, report, on_reply, state_ptr) {
            Ok(()) => SendOutcome::Sent,
            Err(e) => {
                self.fail_streak = self.fail_streak.saturating_add(1);
                let ok = self.state.ok_count.load(Ordering::Acquire);
                let fail = self.state.fail_count.load(Ordering::Acquire);
                if self.fail_streak >= FAIL_STREAK_LIMIT {
                    crate::logf!(
                        "dualsense pad {slot}: Bluetooth service stopped after {} call failures (ok {ok}, err {fail}, last: {e})",
                        self.fail_streak
                    );
                    SendOutcome::Failed
                } else {
                    SendOutcome::Busy
                }
            }
        }
    }

    fn submit_with_callback(
        &mut self,
        address: &str,
        report: &[u8],
        callback: Filter,
        ctx: *mut c_void,
    ) -> Result<(), String> {
        format_send_data_payload(address, report, &mut self.payload_buf);
        let mut err = LsError::default();
        let mut token: Token = 0;
        self.state.inflight.fetch_add(1, Ordering::AcqRel);
        // SAFETY: `self.handle` is registered and attached; `payload_buf` ends with NUL;
        // `ctx` points into heap-pinned state owned by `self` that outlives `LSUnregister`.
        let ok = unsafe {
            (self.api.error_init)(&mut err);
            (self.api.call_one_reply)(
                self.handle,
                BT_SEND_DATA_URI.as_ptr(),
                self.payload_buf.as_ptr().cast(),
                callback,
                ctx,
                &mut token,
                &mut err,
            )
        };
        if !ok {
            self.state.inflight.fetch_sub(1, Ordering::AcqRel);
            let msg = describe_error(&err);
            // SAFETY: `err` initialised above.
            unsafe { (self.api.error_free)(&mut err) };
            return Err(msg);
        }
        // SAFETY: `err` initialised above.
        unsafe { (self.api.error_free)(&mut err) };
        Ok(())
    }
}

impl Drop for LunaBus {
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_millis(80);
        while self.state.inflight.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            self.pump();
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut err = LsError::default();
        // SAFETY: unregistering before `self.state` and `self.probe_slots` drop prevents any late
        // callback from touching freed memory.
        unsafe {
            (self.api.error_init)(&mut err);
            (self.api.unregister)(self.handle, &mut err);
            (self.api.error_free)(&mut err);
            (self.api.context_unref)(self.context);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::ffi::CString;

    struct QueuedReply {
        callback: Filter,
        ctx: usize,
        payload: CString,
        delay_pumps: usize,
    }

    struct FakeLunaEnv {
        register_names: Vec<Option<String>>,
        unregistered: usize,
        scripted_replies: VecDeque<(String, usize)>,
        pending: VecDeque<QueuedReply>,
    }

    static FAKE_ENV: Mutex<Option<FakeLunaEnv>> = Mutex::new(None);
    static FAKE_TEST_LOCK: Mutex<()> = Mutex::new(());

    unsafe extern "C" fn fake_error_init(err: *mut LsError) {
        // SAFETY: test helper initialising valid `LsError`.
        unsafe {
            (*err).error_code = 0;
            (*err).message = std::ptr::null_mut();
        }
    }

    unsafe extern "C" fn fake_error_free(_err: *mut LsError) {}

    unsafe extern "C" fn fake_register(
        name: *const c_char,
        handle: *mut Handle,
        _err: *mut LsError,
    ) -> bool {
        let recorded = if name.is_null() {
            None
        } else {
            // SAFETY: valid C string if non-null.
            Some(
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let mut guard = FAKE_ENV.lock().unwrap();
        guard.as_mut().unwrap().register_names.push(recorded);
        // SAFETY: valid out pointer.
        unsafe {
            *handle = 0x1000usize as Handle;
        }
        true
    }

    unsafe extern "C" fn fake_unregister(_handle: Handle, _err: *mut LsError) -> bool {
        let mut guard = FAKE_ENV.lock().unwrap();
        if let Some(env) = guard.as_mut() {
            env.unregistered += 1;
        }
        true
    }

    unsafe extern "C" fn fake_context_attach(
        _handle: Handle,
        _ctx: *mut c_void,
        _err: *mut LsError,
    ) -> bool {
        true
    }

    unsafe extern "C" fn fake_call_one_reply(
        _handle: Handle,
        _uri: *const c_char,
        _payload: *const c_char,
        callback: Filter,
        ctx: *mut c_void,
        token: *mut Token,
        _err: *mut LsError,
    ) -> bool {
        let mut guard = FAKE_ENV.lock().unwrap();
        let env = guard.as_mut().unwrap();
        if let Some((reply_json, delay_pumps)) = env.scripted_replies.pop_front() {
            env.pending.push_back(QueuedReply {
                callback,
                ctx: ctx as usize,
                payload: CString::new(reply_json).unwrap(),
                delay_pumps,
            });
        }
        // SAFETY: valid out pointer.
        unsafe {
            *token = 1;
        }
        true
    }

    unsafe extern "C" fn fake_message_payload(msg: Message) -> *const c_char {
        msg.cast::<c_char>()
    }

    unsafe extern "C" fn fake_context_new() -> *mut c_void {
        0x2000usize as *mut c_void
    }

    unsafe extern "C" fn fake_context_iteration(_ctx: *mut c_void, _may_block: c_int) -> c_int {
        let ready = {
            let mut guard = FAKE_ENV.lock().unwrap();
            let env = guard.as_mut().unwrap();
            let mut ready = None;
            let mut deferred = VecDeque::new();
            while let Some(mut item) = env.pending.pop_front() {
                if item.delay_pumps == 0 && ready.is_none() {
                    ready = Some(item);
                } else {
                    item.delay_pumps = item.delay_pumps.saturating_sub(1);
                    deferred.push_back(item);
                }
            }
            env.pending = deferred;
            ready
        };
        if let Some(item) = ready {
            // SAFETY: invoking callback with live CString payload pointer.
            unsafe {
                (item.callback)(
                    0x1000usize as Handle,
                    item.payload.as_ptr().cast_mut().cast(),
                    item.ctx as *mut c_void,
                );
            }
            1
        } else {
            0
        }
    }

    unsafe extern "C" fn fake_context_unref(_ctx: *mut c_void) {}

    fn fake_api() -> ApiFns {
        ApiFns {
            error_init: fake_error_init,
            error_free: fake_error_free,
            register: fake_register,
            unregister: fake_unregister,
            context_attach: fake_context_attach,
            call_one_reply: fake_call_one_reply,
            message_payload: fake_message_payload,
            context_new: fake_context_new,
            context_iteration: fake_context_iteration,
            context_unref: fake_context_unref,
        }
    }

    #[test]
    fn send_data_payload_matches_strict_bluetooth2_schema() {
        let mut buf = Vec::new();
        format_send_data_payload("aa:bb:cc:dd:ee:ff", &[0x31, 0, 10, 100, 255], &mut buf);
        assert_eq!(
            std::str::from_utf8(&buf[..buf.len() - 1]).unwrap(),
            r#"{"address":"aa:bb:cc:dd:ee:ff","reportData":[49,0,10,100,255]}"#
        );
        assert_eq!(*buf.last().unwrap(), 0, "NUL-terminated for C FFI");
    }

    #[test]
    fn reply_parsers_recognize_ok_and_error_106() {
        assert!(reply_is_ok(r#"{"returnValue":true}"#));
        assert!(reply_is_ok(r#"{"returnValue" : true, "foo": 1}"#));
        assert!(!reply_is_ok(r#"{"returnValue":false,"errorCode":106}"#));
        assert!(reply_is_device_unavailable(
            r#"{"returnValue":false,"errorCode":106,"errorText":"Device unavailable"}"#
        ));
        assert!(reply_is_device_unavailable(r#"{"errorCode" : 106}"#));
        assert!(!reply_is_device_unavailable(
            r#"{"returnValue":false,"errorCode":1060}"#
        ));
    }

    #[test]
    fn scrub_macs_removes_colon_dash_and_json_address_fields() {
        assert_eq!(
            scrub_macs(r#"{"errorCode":106,"errorText":"Device aa:bb:cc:dd:ee:ff unavailable"}"#),
            r#"{"errorCode":106,"errorText":"Device <mac> unavailable"}"#
        );
        assert_eq!(
            scrub_macs(r#"{"address":"11-22-33-44-55-66","errorText":"bad AA-BB-CC-DD-EE-FF"}"#),
            r#"{"address":"<mac>","errorText":"bad <mac>"}"#
        );
        assert_eq!(
            scrub_macs(r#"{"address": "aabbccddeeff","errorCode":5}"#),
            r#"{"address": "<mac>","errorCode":5}"#
        );
    }

    #[test]
    fn luna_bus_always_registers_anonymously_and_stops_after_three_refusals() {
        let _lock = FAKE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        *FAKE_ENV.lock().unwrap() = Some(FakeLunaEnv {
            register_names: Vec::new(),
            unregistered: 0,
            scripted_replies: VecDeque::from([
                (
                    r#"{"returnValue":false,"errorCode":5,"errorText":"denied aa:bb:cc:dd:ee:ff"}"#
                        .into(),
                    0,
                ),
                (
                    r#"{"returnValue":false,"errorCode":5,"errorText":"denied aa:bb:cc:dd:ee:ff"}"#
                        .into(),
                    0,
                ),
                (
                    r#"{"returnValue":false,"errorCode":5,"errorText":"denied aa:bb:cc:dd:ee:ff"}"#
                        .into(),
                    0,
                ),
            ]),
            pending: VecDeque::new(),
        });

        let mut bus = LunaBus::open_with_api(fake_api()).expect("fake luna open");
        assert_eq!(
            FAKE_ENV.lock().unwrap().as_ref().unwrap().register_names,
            vec![None],
            "Luna must always register anonymously (NULL), never with crate::APP_ID"
        );

        assert_eq!(
            bus.send(0, "aa:bb:cc:dd:ee:ff", &[0x31, 0]),
            SendOutcome::Sent
        );
        assert_eq!(
            bus.send(0, "aa:bb:cc:dd:ee:ff", &[0x31, 1]),
            SendOutcome::Sent
        );
        assert_eq!(
            bus.send(0, "aa:bb:cc:dd:ee:ff", &[0x31, 2]),
            SendOutcome::Sent
        );
        // Fourth send sees 3 consecutive refusals in check_replies and stops Luna.
        let err = bus.check_replies().expect_err("3 refusals must stop Luna");
        assert!(err.contains("3 consecutive refusals"));
        assert!(
            !err.contains("aa:bb:cc:dd:ee:ff"),
            "MAC must be scrubbed: {err}"
        );
        assert!(err.contains("<mac>"));
        assert_eq!(
            bus.send(0, "aa:bb:cc:dd:ee:ff", &[0x31, 3]),
            SendOutcome::Failed
        );

        drop(bus);
        assert_eq!(FAKE_ENV.lock().unwrap().as_ref().unwrap().unregistered, 1);
    }

    #[test]
    fn timed_out_probe_late_reply_cannot_contaminate_next_probe() {
        let _lock = FAKE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // First probe (0x36) replies late with `true` after 50 pumps (so it times out first).
        // Second probe (0x32) replies immediately with `false` (refused).
        *FAKE_ENV.lock().unwrap() = Some(FakeLunaEnv {
            register_names: Vec::new(),
            unregistered: 0,
            scripted_replies: VecDeque::from([
                (r#"{"returnValue":true}"#.into(), 50),
                (r#"{"returnValue":false,"errorCode":5,"errorText":"0x32 refused 11:22:33:44:55:66"}"#.into(), 0),
            ]),
            pending: VecDeque::new(),
        });

        let mut bus = LunaBus::open_with_api(fake_api()).expect("fake luna open");
        let stop = AtomicBool::new(false);
        // First probe times out quickly.
        let first = bus.probe_with_timeout(
            "11:22:33:44:55:66",
            &[0x36; 8],
            Duration::from_millis(6),
            &stop,
        );
        assert!(first.is_err());

        // Drain pumps so the first probe's late `true` reply arrives right as probe 2 runs.
        for _ in 0..60 {
            bus.pump();
        }
        let second = bus.probe_with_timeout(
            "11:22:33:44:55:66",
            &[0x32; 8],
            Duration::from_millis(50),
            &stop,
        );
        let err = second.expect_err("second probe must see its own refusal, not probe 1's late ok");
        assert!(
            !err.contains("11:22:33:44:55:66"),
            "MAC must be scrubbed: {err}"
        );
        assert!(err.contains("<mac>"));
    }
}
