//! Runtime-loaded Luna bus client (`libluna-service2.so.3` + `libglib-2.0.so.0`) for sending
//! Bluetooth HID output reports through webOS's `com.webos.service.bluetooth2/hid/internal/sendData`
//! without root privileges or spawning subprocesses.
//!
//! Ported from Punktfunk `client-webos` (`src/platform/webos/ls2.rs`, Copyright (c) 2026 unom -
//! Enrico Bühler, MIT OR Apache-2.0) and Aurora TV (`dualsense_audio.c`, GuiDev1994/aurora-tv,
//! GPL-3.0), changed by Rubylight, 2027-01-02: uses `libloading` runtime symbol lookup, caps
//! in-flight requests, tracks consecutive refusals and stalls, and never logs Bluetooth MAC
//! addresses.

use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;

/// Public-group webOS Bluetooth HID output method reachable from Developer Mode app jails.
pub const BT_SEND_DATA_URI: &CStr = c"luna://com.webos.service.bluetooth2/hid/internal/sendData";
/// Maximum unacknowledged `sendData` calls allowed in flight on one bus.
pub const MAX_INFLIGHT: u32 = 8;
/// Consecutive service refusals before falling back to hidraw / standard SDL.
pub const FAIL_STREAK_LIMIT: u32 = 20;
/// Maximum time the bus may stay full without accepting a report before falling back.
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

struct Api {
    _ls2: Library,
    _glib: Library,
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

// SAFETY: loaded function pointers and libraries live for the process lifetime and are only
// invoked per `Bus` thread contract.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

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

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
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
            Ok(Api {
                _ls2: ls2,
                _glib: glib,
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
            })
        }
    })
    .as_ref()
    .map_err(Clone::clone)
}

fn describe_error(err: &LsError) -> String {
    if err.message.is_null() {
        format!("code {}", err.error_code)
    } else {
        // SAFETY: LS2 owns `message` until `LSErrorFree`.
        let msg = unsafe { CStr::from_ptr(err.message) }.to_string_lossy();
        format!("{msg} (code {})", err.error_code)
    }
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
    inflight: AtomicU32,
    ok_count: AtomicU32,
    fail_count: AtomicU32,
    unavailable: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl Default for ReplyState {
    fn default() -> Self {
        Self {
            inflight: AtomicU32::new(0),
            ok_count: AtomicU32::new(0),
            fail_count: AtomicU32::new(0),
            unavailable: AtomicBool::new(false),
            last_error: Mutex::new(None),
        }
    }
}

unsafe extern "C" fn on_reply(_sh: Handle, reply: Message, ctx: *mut c_void) -> bool {
    let Ok(api) = api() else {
        return true;
    };
    // SAFETY: `ctx` points into `LunaBus::state`, kept alive until after `LSUnregister`.
    let state = unsafe { &*ctx.cast::<ReplyState>() };
    state.inflight.fetch_sub(1, Ordering::AcqRel);
    // SAFETY: `reply` is valid for the duration of the callback.
    let raw = unsafe { (api.message_payload)(reply) };
    let text = if raw.is_null() {
        std::borrow::Cow::Borrowed("(no payload)")
    } else {
        // SAFETY: LS2 guarantees a NUL-terminated JSON string for the callback.
        unsafe { CStr::from_ptr(raw) }.to_string_lossy()
    };
    if reply_is_ok(&text) {
        state.ok_count.fetch_add(1, Ordering::AcqRel);
    } else {
        state.fail_count.fetch_add(1, Ordering::AcqRel);
        if reply_is_device_unavailable(&text) {
            state.unavailable.store(true, Ordering::Release);
        }
        let mut last = state.last_error.lock().unwrap_or_else(|p| p.into_inner());
        *last = Some(text.into_owned());
    }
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
    api: &'static Api,
    state: Box<ReplyState>,
    seen_ok: u32,
    seen_fail: u32,
    fail_streak: u32,
    busy_since: Option<Instant>,
    refusal_logged: bool,
    payload_buf: Vec<u8>,
}

// SAFETY: `LunaBus` owns its private `LSHandle` and `GMainContext` exclusively, never binds the
// context as a thread-default, and only calls GLib/LS2 functions under `&mut self` or `Drop`.
unsafe impl Send for LunaBus {}

impl LunaBus {
    /// Opens a private `GMainContext` and registers a Luna handle (trying `crate::APP_ID`, then
    /// anonymous). Returns `Err` cleanly when `libluna-service2` is absent or refused.
    pub fn open() -> Result<Self, String> {
        let api = api()?;
        let app_name = CString::new(crate::APP_ID).ok();
        let mut err = LsError::default();
        let mut handle: Handle = std::ptr::null_mut();

        let registered = if let Some(name) = &app_name {
            // SAFETY: live locals and NUL-terminated C string.
            let ok = unsafe {
                (api.error_init)(&mut err);
                (api.register)(name.as_ptr(), &mut handle, &mut err)
            };
            if ok && !handle.is_null() {
                // SAFETY: `err` initialised above.
                unsafe { (api.error_free)(&mut err) };
                true
            } else {
                // SAFETY: `err` initialised above.
                unsafe { (api.error_free)(&mut err) };
                handle = std::ptr::null_mut();
                false
            }
        } else {
            false
        };

        if !registered {
            // SAFETY: anonymous registration (`NULL` name) receives the app's public permissions.
            let ok = unsafe {
                (api.error_init)(&mut err);
                (api.register)(std::ptr::null(), &mut handle, &mut err)
            };
            if !ok || handle.is_null() {
                let msg = describe_error(&err);
                // SAFETY: `err` initialised above.
                unsafe { (api.error_free)(&mut err) };
                return Err(format!("LSRegister failed: {msg}"));
            }
            // SAFETY: `err` initialised above.
            unsafe { (api.error_free)(&mut err) };
        }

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
            state: Box::new(ReplyState::default()),
            seen_ok: 0,
            seen_fail: 0,
            fail_streak: 0,
            busy_since: None,
            refusal_logged: false,
            payload_buf: Vec::with_capacity(2048),
        })
    }

    /// Dispatches any replies that have arrived without blocking.
    pub fn pump(&self) {
        // SAFETY: `self.context` is live and owned by this thread.
        while unsafe { (self.api.context_iteration)(self.context, 0) } != 0 {}
    }

    /// Sends one probe report and waits up to [`PROBE_TIMEOUT`] for its reply.
    pub fn probe(&mut self, address: &str, report: &[u8]) -> Result<(), String> {
        let before_ok = self.state.ok_count.load(Ordering::Acquire);
        let before_fail = self.state.fail_count.load(Ordering::Acquire);
        self.submit_raw(address, report)?;
        let deadline = Instant::now() + PROBE_TIMEOUT;
        while Instant::now() < deadline {
            self.pump();
            if self.state.ok_count.load(Ordering::Acquire) != before_ok {
                self.seen_ok = self.state.ok_count.load(Ordering::Acquire);
                self.seen_fail = self.state.fail_count.load(Ordering::Acquire);
                return Ok(());
            }
            if self.state.fail_count.load(Ordering::Acquire) != before_fail {
                let err = self
                    .state
                    .last_error
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                    .unwrap_or_else(|| "refused".into());
                return Err(format!("Bluetooth service refused probe: {err}"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Err("Bluetooth service did not answer probe".into())
    }

    /// Checks asynchronous replies; returns `Err(reason)` if the service permanently refused or
    /// dropped the device.
    pub fn check_replies(&mut self, slot: u8) -> Result<(), &'static str> {
        self.pump();
        if self.state.unavailable.load(Ordering::Acquire) {
            return Err("device unavailable (error 106)");
        }
        let ok = self.state.ok_count.load(Ordering::Acquire);
        let fail = self.state.fail_count.load(Ordering::Acquire);
        if fail != self.seen_fail {
            if !self.refusal_logged {
                self.refusal_logged = true;
                let detail = self
                    .state
                    .last_error
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                    .unwrap_or_default();
                crate::logf!("dualsense pad {slot}: Bluetooth service refused report: {detail}");
            }
            if ok == self.seen_ok {
                self.fail_streak = self.fail_streak.saturating_add(fail - self.seen_fail);
            } else {
                self.fail_streak = 0;
            }
            self.seen_ok = ok;
            self.seen_fail = fail;
            if self.fail_streak >= FAIL_STREAK_LIMIT {
                return Err("repeated refusals");
            }
        } else if ok != self.seen_ok {
            self.fail_streak = 0;
            self.seen_ok = ok;
        }
        Ok(())
    }

    /// Submits one Bluetooth HID output report asynchronously.
    pub fn send(&mut self, slot: u8, address: &str, report: &[u8]) -> SendOutcome {
        if let Err(why) = self.check_replies(slot) {
            crate::logf!("dualsense pad {slot}: Bluetooth service stopped ({why})");
            return SendOutcome::Failed;
        }
        if self.state.inflight.load(Ordering::Acquire) >= MAX_INFLIGHT {
            let now = Instant::now();
            let since = *self.busy_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= STALL_LIMIT {
                crate::logf!("dualsense pad {slot}: Bluetooth service stalled");
                return SendOutcome::Failed;
            }
            return SendOutcome::Busy;
        }
        self.busy_since = None;
        match self.submit_raw(address, report) {
            Ok(()) => SendOutcome::Sent,
            Err(e) => {
                crate::logf!("dualsense pad {slot}: Bluetooth service call failed: {e}");
                SendOutcome::Failed
            }
        }
    }

    fn submit_raw(&mut self, address: &str, report: &[u8]) -> Result<(), String> {
        format_send_data_payload(address, report, &mut self.payload_buf);
        let mut err = LsError::default();
        let mut token: Token = 0;
        self.state.inflight.fetch_add(1, Ordering::AcqRel);
        // SAFETY: `self.handle` is registered and attached; `payload_buf` ends with NUL;
        // `self.state` is heap-pinned in `Box` and outlives `LSUnregister` in `Drop`.
        let ok = unsafe {
            (self.api.error_init)(&mut err);
            (self.api.call_one_reply)(
                self.handle,
                BT_SEND_DATA_URI.as_ptr(),
                self.payload_buf.as_ptr().cast(),
                on_reply,
                std::ptr::from_ref(self.state.as_ref()).cast_mut().cast(),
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
        // SAFETY: unregistering before `self.state` drops prevents any late callback.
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
}
