//! Crystal-locked Wayland `wl_surface.frame` clock and stratified NDL render-buffer sampler.
//!
//! Opens `libwayland-client.so.0` at run time (no build-time Wayland SDK dependency) on its own
//! `wl_display` connection in a background thread so it never contends with SDL's display, never
//! attaches a GPU buffer, and never blocks the main/input thread.
//!
//! Both the initial `wl_registry` handshake and the steady-state frame loop use non-blocking
//! `wl_display_prepare_read` / `ppoll` / `wl_display_read_events` / `wl_display_dispatch_pending`
//! multiplexed with a cancellation pipe, so a silent or disconnected compositor can never stall
//! stream teardown or spin the CPU.

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{self, null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use libloading::Library;

use super::{PhaseBridge, TickOutcome, VsyncEstimator};
use crate::logf;
use crate::ndl;

#[repr(C)]
pub(super) struct WlDisplay {
    _private: [u8; 0],
}
#[repr(C)]
struct WlProxy {
    _private: [u8; 0],
}
#[repr(C)]
struct WlInterface {
    _private: [u8; 0],
}

#[repr(C)]
union WlArgument {
    u: u32,
    s: *const c_char,
    o: *mut c_void,
}

type FnConnectToFd = unsafe extern "C" fn(c_int) -> *mut WlDisplay;
type FnDisconnect = unsafe extern "C" fn(*mut WlDisplay);
type FnPrepareRead = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnReadEvents = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnCancelRead = unsafe extern "C" fn(*mut WlDisplay);
type FnDispatchPending = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnFlush = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnGetFd = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnGetError = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnMarshalArray = unsafe extern "C" fn(*mut WlProxy, u32, *mut WlArgument);
type FnMarshalArrayCtor =
    unsafe extern "C" fn(*mut WlProxy, u32, *mut WlArgument, *const WlInterface) -> *mut WlProxy;
type FnMarshalArrayCtorVer = unsafe extern "C" fn(
    *mut WlProxy,
    u32,
    *mut WlArgument,
    *const WlInterface,
    u32,
) -> *mut WlProxy;
type FnAddListener = unsafe extern "C" fn(*mut WlProxy, *const c_void, *mut c_void) -> c_int;
type FnDestroy = unsafe extern "C" fn(*mut WlProxy);

pub(super) struct WlApi {
    connect_to_fd: FnConnectToFd,
    disconnect: FnDisconnect,
    prepare_read: FnPrepareRead,
    read_events: FnReadEvents,
    cancel_read: FnCancelRead,
    dispatch_pending: FnDispatchPending,
    flush: FnFlush,
    get_fd: FnGetFd,
    get_error: FnGetError,
    marshal_array: FnMarshalArray,
    marshal_array_ctor: FnMarshalArrayCtor,
    marshal_array_ctor_ver: FnMarshalArrayCtorVer,
    add_listener: FnAddListener,
    destroy: FnDestroy,
    i_registry: *const WlInterface,
    i_compositor: *const WlInterface,
    i_surface: *const WlInterface,
    i_callback: *const WlInterface,
    _lib: Library,
}

// SAFETY: `WlApi` holds immutable dynamic library function/interface pointers; all Wayland calls
// happen exclusively on the single `wl-vsync` background thread.
unsafe impl Send for WlApi {}

impl WlApi {
    pub(super) fn load() -> Result<Self, String> {
        // SAFETY: standard system libwayland-client.so.0 exports with stable Wayland 1.2+ ABI.
        unsafe {
            let lib = Library::new("libwayland-client.so.0")
                .map_err(|e| format!("libwayland-client.so.0: {e}"))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get($name)
                        .map_err(|e| format!("missing {}: {e}", stringify!($name)))?
                };
            }
            let i_registry: *const WlInterface = lib
                .get::<*const WlInterface>(b"wl_registry_interface\0")
                .map_err(|e| format!("missing wl_registry_interface: {e}"))?
                .into_raw()
                .as_raw_ptr()
                .cast();
            let i_compositor: *const WlInterface = lib
                .get::<*const WlInterface>(b"wl_compositor_interface\0")
                .map_err(|e| format!("missing wl_compositor_interface: {e}"))?
                .into_raw()
                .as_raw_ptr()
                .cast();
            let i_surface: *const WlInterface = lib
                .get::<*const WlInterface>(b"wl_surface_interface\0")
                .map_err(|e| format!("missing wl_surface_interface: {e}"))?
                .into_raw()
                .as_raw_ptr()
                .cast();
            let i_callback: *const WlInterface = lib
                .get::<*const WlInterface>(b"wl_callback_interface\0")
                .map_err(|e| format!("missing wl_callback_interface: {e}"))?
                .into_raw()
                .as_raw_ptr()
                .cast();
            Ok(Self {
                connect_to_fd: sym!(b"wl_display_connect_to_fd\0"),
                disconnect: sym!(b"wl_display_disconnect\0"),
                prepare_read: sym!(b"wl_display_prepare_read\0"),
                read_events: sym!(b"wl_display_read_events\0"),
                cancel_read: sym!(b"wl_display_cancel_read\0"),
                dispatch_pending: sym!(b"wl_display_dispatch_pending\0"),
                flush: sym!(b"wl_display_flush\0"),
                get_fd: sym!(b"wl_display_get_fd\0"),
                get_error: sym!(b"wl_display_get_error\0"),
                marshal_array: sym!(b"wl_proxy_marshal_array\0"),
                marshal_array_ctor: sym!(b"wl_proxy_marshal_array_constructor\0"),
                marshal_array_ctor_ver: sym!(b"wl_proxy_marshal_array_constructor_versioned\0"),
                add_listener: sym!(b"wl_proxy_add_listener\0"),
                destroy: sym!(b"wl_proxy_destroy\0"),
                i_registry,
                i_compositor,
                i_surface,
                i_callback,
                _lib: lib,
            })
        }
    }

    pub(super) unsafe fn connect_fd(&self, fd: c_int) -> *mut WlDisplay {
        // SAFETY: caller passes a valid connected Wayland socket fd whose ownership transfers to
        // libwayland, including on failure.
        unsafe { (self.connect_to_fd)(fd) }
    }
}

// SDL may already own WAYLAND_SOCKET. Open only a fresh local display connection.
// On Linux a full AF_UNIX backlog returns EAGAIN immediately on a nonblocking fd.
// Any incomplete connect disables the optional sampler for this stream.
fn connect_socket(path: &Path) -> Option<OwnedFd> {
    let path = path.as_os_str().as_bytes();
    // SAFETY: zero is a valid initial value for sockaddr_un, including the path terminator.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path.is_empty() || path.len() >= addr.sun_path.len() || path.contains(&0) {
        return None;
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (out, byte) in addr.sun_path.iter_mut().zip(path) {
        *out = *byte as c_char;
    }
    // SAFETY: creates a new local socket with no inherited descriptor.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: unique ownership of the socket just created.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: addr is initialized and lives until connect returns.
    let rc = unsafe {
        libc::connect(
            fd,
            ptr::from_ref(&addr).cast(),
            size_of_val(&addr) as libc::socklen_t,
        )
    };
    (rc == 0).then_some(socket)
}

fn connect_display(api: &WlApi) -> *mut WlDisplay {
    let mut path =
        PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into()));
    if !path.is_absolute() {
        let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
            return null_mut();
        };
        path = PathBuf::from(dir).join(path);
    }
    let Some(socket) = connect_socket(&path) else {
        return null_mut();
    };
    // SAFETY: Wayland owns the connected socket, including on failure.
    unsafe { api.connect_fd(socket.into_raw_fd()) }
}

// SDL_webOSGetRefreshRate also returns guesses from supportFrc. Require the actual
// SoC output field on every session and confirm it with measured callbacks.
fn output_rate(answer: &[u8], config: super::PhaseConfig) -> Option<u32> {
    let json: serde_json::Value = serde_json::from_slice(answer).ok()?;
    if json["returnValue"] == false {
        return None;
    }
    let value = &json["configs"]["tv.hw.SoCOutputFrameRate"];
    // webOS 6 names the unit: "120Hz".
    let hz = value.as_f64().or_else(|| {
        let text = value.as_str()?.trim();
        let number = text.strip_suffix("Hz").unwrap_or(text);
        number.trim_end().parse::<f64>().ok()
    })?;
    let rate = (hz * 100.0).round() as u32;
    // SDL parses the integer part of this field. Do not accept a stale panel probe.
    let told = config.screen_rate_x100;
    let agrees =
        told == rate || told == rate / 100 * 100 || told == rate.div_ceil(100).saturating_mul(100);
    (agrees && super::fits_panel(config.stream_fps, rate)).then_some(rate)
}

fn panel_rate(config: super::PhaseConfig) -> Option<u32> {
    let answer = crate::locale::ask_webos(
        "luna://com.webos.service.config/getConfigs",
        r#"{"configNames":["tv.hw.SoCOutputFrameRate"]}"#,
    );
    let rate = answer.as_deref().and_then(|json| output_rate(json, config));
    if rate.is_none() {
        logf!(
            "phase lock: no confirmed SoC output rate matching {} fps, staying inactive",
            config.stream_fps
        );
    }
    rate
}

/// Number of uniformly stratified phase bins across one video refresh period (~50 Hz sampling =
/// at most 25 samples per 500 ms report window).
const STRATA: u32 = 25;
/// Target spacing between stratified `render_buffer` queries (20 ms ≈ 50 Hz).
const QUEUE_POLL_STEP_NS: i64 = 20_000_000;
/// Maximum time allowed for the initial `wl_registry` + `wl_display.sync` handshake.
const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
/// Poll slice in the steady-state frame loop and handshake loop.
const POLL_SLICE: Duration = Duration::from_millis(20);

/// Cancellation signal that immediately wakes both `ppoll` (via a non-blocking pipe) and
/// `ndl-qpoll` (via a `Condvar`).
struct StopSignal {
    stopped: AtomicBool,
    wake_r: OwnedFd,
    wake_w: OwnedFd,
    qpoll_lock: Mutex<bool>,
    qpoll_cv: Condvar,
}

impl StopSignal {
    fn new() -> Option<Self> {
        let mut fds = [-1_i32; 2];
        // SAFETY: `fds` is a valid 2-element array for `pipe2`.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return None;
        }
        // SAFETY: `pipe2` returned two newly opened file descriptors.
        let (wake_r, wake_w) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        Some(Self {
            stopped: AtomicBool::new(false),
            wake_r,
            wake_w,
            qpoll_lock: Mutex::new(false),
            qpoll_cv: Condvar::new(),
        })
    }

    fn trigger(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            let byte = [1u8; 1];
            // SAFETY: `wake_w` is a valid non-blocking pipe write end owned by `self`.
            let _ = unsafe { libc::write(self.wake_w.as_raw_fd(), byte.as_ptr().cast(), 1) };
            let mut guard = self.qpoll_lock.lock().unwrap_or_else(|p| p.into_inner());
            *guard = true;
            self.qpoll_cv.notify_all();
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn wake_fd(&self) -> c_int {
        self.wake_r.as_raw_fd()
    }

    /// Waits up to `dur` for `trigger()`; returns `true` when stopped.
    fn wait_timeout(&self, dur: Duration) -> bool {
        let guard = self.qpoll_lock.lock().unwrap_or_else(|p| p.into_inner());
        if *guard || self.is_stopped() {
            return true;
        }
        let (guard, _) = self
            .qpoll_cv
            .wait_timeout(guard, dur)
            .unwrap_or_else(|p| p.into_inner());
        *guard || self.is_stopped()
    }
}

struct LoopState<'a> {
    api: &'a WlApi,
    bridge: Arc<PhaseBridge>,
    estimator: VsyncEstimator,
    stop: Arc<StopSignal>,
    compositor: *mut WlProxy,
    surface: *mut WlProxy,
    sync_cb: *mut WlProxy,
    sync_done: bool,
    pending_cb: *mut WlProxy,
    logged_ready: bool,
    /// The callbacks matched this display at least once in this stream.
    matched: bool,
    last_lock: Instant,
    /// Callbacks since `last_lock`, for the log: none, or some that don't fit.
    unmatched_ticks: u32,
}

#[repr(C)]
struct RegistryListener {
    global: unsafe extern "C" fn(*mut c_void, *mut WlProxy, u32, *const c_char, u32),
    global_remove: unsafe extern "C" fn(*mut c_void, *mut WlProxy, u32),
}

#[repr(C)]
struct CallbackListener {
    done: unsafe extern "C" fn(*mut c_void, *mut WlProxy, u32),
}

static REGISTRY_LISTENER: RegistryListener = RegistryListener {
    global: on_global,
    global_remove: on_global_remove,
};

static SYNC_LISTENER: CallbackListener = CallbackListener { done: on_sync_done };

static CALLBACK_LISTENER: CallbackListener = CallbackListener {
    done: on_frame_done,
};

unsafe extern "C" fn on_global(
    data: *mut c_void,
    registry: *mut WlProxy,
    name: u32,
    interface: *const c_char,
    version: u32,
) {
    if data.is_null() || interface.is_null() {
        return;
    }
    // SAFETY: `data` points to `LoopState` alive on the `wl-vsync` thread; `interface` is a valid
    // Wayland C string.
    let mut state = unsafe { &*data.cast::<RefCell<LoopState<'_>>>() }.borrow_mut();
    let iface = unsafe { CStr::from_ptr(interface) };
    if state.compositor.is_null() && iface.to_bytes() == b"wl_compositor" {
        let bind_ver = version.min(3);
        let mut args = [
            WlArgument { u: name },
            WlArgument { s: interface },
            WlArgument { u: bind_ver },
            WlArgument { o: null_mut() },
        ];
        // Opcode 0 = `wl_registry.bind` ("usun").
        state.compositor = unsafe {
            (state.api.marshal_array_ctor_ver)(
                registry,
                0,
                args.as_mut_ptr(),
                state.api.i_compositor,
                bind_ver,
            )
        };
    }
}

unsafe extern "C" fn on_global_remove(_data: *mut c_void, _registry: *mut WlProxy, _name: u32) {}

unsafe extern "C" fn on_sync_done(data: *mut c_void, callback: *mut WlProxy, _cb_data: u32) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` points to `LoopState` alive on the `wl-vsync` thread.
    let mut state = unsafe { &*data.cast::<RefCell<LoopState<'_>>>() }.borrow_mut();
    state.sync_done = true;
    if state.sync_cb == callback {
        state.sync_cb = null_mut();
    }
    unsafe { (state.api.destroy)(callback) };
}

unsafe extern "C" fn on_frame_done(data: *mut c_void, callback: *mut WlProxy, _cb_ms: u32) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` points to `LoopState` alive on the `wl-vsync` thread.
    let mut state = unsafe { &*data.cast::<RefCell<LoopState<'_>>>() }.borrow_mut();
    let now = state.bridge.now_ns();
    if state.pending_cb == callback {
        state.pending_cb = null_mut();
    }
    unsafe { (state.api.destroy)(callback) };

    state.unmatched_ticks = state.unmatched_ticks.saturating_add(1);
    match state.estimator.on_tick(now) {
        TickOutcome::Locked(clock) => {
            if !state.logged_ready {
                state.logged_ready = true;
                logf!(
                    "phase lock: Wayland VSync ready (ui {:.3} ms, display {:.3} ms)",
                    state.estimator.ui_period_ns() as f64 / 1_000_000.0,
                    clock.period_ns as f64 / 1_000_000.0
                );
            }
            state.matched = true;
            state.last_lock = Instant::now();
            state.unmatched_ticks = 0;
            state.bridge.update_clock(clock);
        }
        TickOutcome::Lost => {
            state.logged_ready = false;
            state.bridge.clear_clock();
        }
        TickOutcome::Acquiring | TickOutcome::Ignored => {}
    }

    if !state.stop.is_stopped() {
        request_frame(&mut state, data);
    }
}

fn request_frame(state: &mut LoopState<'_>, data: *mut c_void) {
    if state.surface.is_null() || !state.pending_cb.is_null() {
        return;
    }
    let mut args = [WlArgument { o: null_mut() }];
    // SAFETY: Opcode 3 = `wl_surface.frame` ("n"), opcode 6 = `wl_surface.commit` ("").
    unsafe {
        let cb = (state.api.marshal_array_ctor)(
            state.surface,
            3,
            args.as_mut_ptr(),
            state.api.i_callback,
        );
        if !cb.is_null() {
            let listener = ptr::addr_of!(CALLBACK_LISTENER).cast();
            (state.api.add_listener)(cb, listener, data);
            state.pending_cb = cb;
            (state.api.marshal_array)(state.surface, 6, null_mut());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PollStep {
    /// One or more Wayland events were read and dispatched.
    Dispatched,
    /// Timeout slice elapsed (or socket became writable for retry flush).
    Timeout,
    /// Cancellation signal was triggered.
    Stopped,
    /// Terminal poll event (`POLLHUP`, `POLLERR`, `POLLNVAL`), EOF, or Wayland protocol error.
    Disconnected,
}

/// Runs one non-blocking Wayland prepare/flush/ppoll/read/dispatch step, waking immediately on
/// `stop` or terminal socket events so the loop can neither hang nor spin.
unsafe fn poll_once(
    api: &WlApi,
    dpy: *mut WlDisplay,
    wl_fd: c_int,
    stop: &StopSignal,
    timeout: Duration,
) -> PollStep {
    if stop.is_stopped() {
        return PollStep::Stopped;
    }
    // SAFETY: caller owns `dpy` exclusively on the `wl-vsync` thread.
    unsafe {
        if (api.prepare_read)(dpy) != 0 {
            if (api.dispatch_pending)(dpy) < 0 || (api.get_error)(dpy) != 0 {
                return PollStep::Disconnected;
            }
            return PollStep::Dispatched;
        }

        let mut want_out = false;
        loop {
            let rc = (api.flush)(dpy);
            if rc >= 0 {
                break;
            }
            let err = std::io::Error::last_os_error().raw_os_error();
            if err == Some(libc::EAGAIN) || err == Some(libc::EWOULDBLOCK) {
                want_out = true;
                break;
            }
            if err == Some(libc::EINTR) {
                continue;
            }
            (api.cancel_read)(dpy);
            return PollStep::Disconnected;
        }

        let mut pfds = [
            libc::pollfd {
                fd: wl_fd,
                events: libc::POLLIN | if want_out { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: stop.wake_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let ts = libc::timespec {
            tv_sec: timeout.as_secs() as libc::time_t,
            tv_nsec: timeout.subsec_nanos() as libc::c_long,
        };
        let rc = libc::ppoll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, &ts, null());
        if rc < 0 {
            (api.cancel_read)(dpy);
            let err = std::io::Error::last_os_error().raw_os_error();
            if err == Some(libc::EINTR) {
                return if stop.is_stopped() {
                    PollStep::Stopped
                } else {
                    PollStep::Timeout
                };
            }
            return PollStep::Disconnected;
        }
        if stop.is_stopped()
            || (pfds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL))
                != 0
        {
            (api.cancel_read)(dpy);
            return PollStep::Stopped;
        }
        if rc == 0 {
            (api.cancel_read)(dpy);
            return PollStep::Timeout;
        }

        let revents = pfds[0].revents;
        if (revents & (libc::POLLERR | libc::POLLNVAL)) != 0 {
            (api.cancel_read)(dpy);
            return PollStep::Disconnected;
        }
        if (revents & libc::POLLIN) != 0 {
            if (api.read_events)(dpy) < 0 {
                return PollStep::Disconnected;
            }
            if (api.dispatch_pending)(dpy) < 0 || (api.get_error)(dpy) != 0 {
                return PollStep::Disconnected;
            }
            return PollStep::Dispatched;
        }

        (api.cancel_read)(dpy);
        if (revents & libc::POLLHUP) != 0 {
            return PollStep::Disconnected;
        }
        if (revents & libc::POLLOUT) != 0 {
            return PollStep::Timeout;
        }
        // Any other unexpected non-zero revents without POLLIN/POLLOUT is treated as terminal so
        // the poll loop can never spin.
        PollStep::Disconnected
    }
}

/// Handle to the running `wl-vsync` and `ndl-qpoll` background threads.
pub struct WaylandVsync {
    stop: Arc<StopSignal>,
    vsync_thread: Option<JoinHandle<()>>,
    qpoll_thread: Option<JoinHandle<()>>,
}

impl WaylandVsync {
    pub fn start(
        bridge: Arc<PhaseBridge>,
        config: super::PhaseConfig,
        generation: u64,
        on_queue_sample: Arc<dyn Fn(i32, u64) + Send + Sync>,
    ) -> Option<Self> {
        let api = match WlApi::load() {
            Ok(api) => api,
            Err(e) => {
                logf!("phase lock: Wayland unavailable ({e})");
                return None;
            }
        };
        let connect = Box::new(connect_display);
        let read_queue: Arc<dyn Fn() -> Option<i32> + Send + Sync> = Arc::new(move || {
            ndl::ndl()
                .ok()
                .and_then(|n| n.render_buffer_for(generation))
        });
        Self::start_with(
            api,
            bridge,
            move || panel_rate(config),
            DEFAULT_HANDSHAKE_TIMEOUT,
            connect,
            read_queue,
            on_queue_sample,
        )
    }

    pub(super) fn start_with(
        api: WlApi,
        bridge: Arc<PhaseBridge>,
        rate: impl FnOnce() -> Option<u32> + Send + 'static,
        handshake_timeout: Duration,
        connect: Box<dyn FnOnce(&WlApi) -> *mut WlDisplay + Send>,
        read_queue: Arc<dyn Fn() -> Option<i32> + Send + Sync>,
        on_queue_sample: Arc<dyn Fn(i32, u64) + Send + Sync>,
    ) -> Option<Self> {
        let stop = Arc::new(StopSignal::new()?);

        let stop_vsync = stop.clone();
        let bridge_vsync = bridge.clone();
        let vsync_thread = match thread::Builder::new()
            .name("wl-vsync".into())
            .spawn(move || {
                run_vsync_loop(
                    api,
                    bridge_vsync,
                    rate,
                    handshake_timeout,
                    connect,
                    stop_vsync,
                )
            }) {
            Ok(thread) => thread,
            Err(e) => {
                logf!("phase lock: could not spawn wl-vsync ({e})");
                bridge.on_vsync_stopped();
                return None;
            }
        };

        let stop_qpoll = stop.clone();
        let bridge_qpoll = bridge.clone();
        let qpoll_thread = match thread::Builder::new()
            .name("ndl-qpoll".into())
            .spawn(move || run_qpoll_loop(bridge_qpoll, stop_qpoll, read_queue, on_queue_sample))
        {
            Ok(thread) => thread,
            Err(e) => {
                logf!("phase lock: could not spawn ndl-qpoll ({e})");
                stop.trigger();
                // The worker owns its connection and may still be asking Luna
                // for the output rate. It checks stop before connecting.
                drop(vsync_thread);
                bridge.on_vsync_stopped();
                return None;
            }
        };

        Some(Self {
            stop,
            vsync_thread: Some(vsync_thread),
            qpoll_thread: Some(qpoll_thread),
        })
    }

    pub fn stop(mut self) {
        self.stop.trigger();
        let until = Instant::now() + Duration::from_millis(100);
        for worker in [self.vsync_thread.take(), self.qpoll_thread.take()]
            .into_iter()
            .flatten()
        {
            while !worker.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(2));
            }
            if worker.is_finished() {
                let _ = worker.join();
            } else {
                // Both workers own their data. A late service reply cannot restart
                // polling or publish data, and NDL keeps its load pinned until return.
                logf!("phase lock: worker still waiting for TV, leaving it to finish");
            }
        }
    }
}

struct VsyncExitGuard {
    bridge: Arc<PhaseBridge>,
    stop: Arc<StopSignal>,
}

impl Drop for VsyncExitGuard {
    fn drop(&mut self) {
        self.bridge.on_vsync_stopped();
        // Wake `ndl-qpoll` so it exits cleanly instead of lingering on a dead Wayland connection.
        self.stop.trigger();
    }
}

struct QpollExitGuard {
    bridge: Arc<PhaseBridge>,
}

impl Drop for QpollExitGuard {
    fn drop(&mut self) {
        self.bridge.on_qpoll_stopped();
    }
}

/// Samples `NDL_DirectVideoGetRenderBufferLength()` on its own thread at stratified phase offsets
/// across the display refresh period, so blocking NDL IPC (1–20 ms spikes) can never delay
/// `wl-vsync` timestamping.
fn run_qpoll_loop(
    bridge: Arc<PhaseBridge>,
    stop: Arc<StopSignal>,
    read_queue: Arc<dyn Fn() -> Option<i32> + Send + Sync>,
    on_queue_sample: Arc<dyn Fn(i32, u64) + Send + Sync>,
) {
    let _exit_guard = QpollExitGuard {
        bridge: bridge.clone(),
    };
    let mut stratum: u32 = 0;
    while !stop.is_stopped() {
        let now = bridge.now_ns();
        let Some(clock) = bridge.fresh_clock(now) else {
            bridge.set_polling_queue(false);
            bridge.check_health();
            if stop.wait_timeout(POLL_SLICE) {
                break;
            }
            continue;
        };
        let period = clock.period_ns.max(1);
        let target_phase = (i64::from(stratum) * period) / i64::from(STRATA);
        stratum = (stratum + 1) % STRATA;

        // Sleep ~20 ms and land on `anchor_ns + k * period + target_phase`.
        let base = now + QUEUE_POLL_STEP_NS;
        let cur_phase = (base - clock.anchor_ns).rem_euclid(period);
        let extra = (target_phase - cur_phase).rem_euclid(period);
        let sleep_ns = (QUEUE_POLL_STEP_NS + extra).clamp(1_000_000, 60_000_000);
        if stop.wait_timeout(Duration::from_nanos(sleep_ns as u64)) {
            break;
        }

        // Re-check stop and clock freshness right before the synchronous NDL query so an expired
        // clock is never polled indefinitely.
        if stop.is_stopped() || bridge.fresh_clock(bridge.now_ns()).is_none() {
            bridge.set_polling_queue(false);
            bridge.check_health();
            continue;
        }

        let asked = nightjar_core::session::now_us();
        let sample = read_queue();
        if stop.is_stopped() {
            break;
        }
        let took = nightjar_core::session::now_us().saturating_sub(asked);
        if let Some(depth) = sample
            && took < (super::QUEUE_STALE_NS / 1000) as u64
            && bridge.fresh_clock(bridge.now_ns()).is_some()
        {
            bridge.push_queue(depth);
            bridge.set_polling_queue(true);
            on_queue_sample(depth, took);
        } else {
            // Queue query failed: immediately restore baseline polling and check queue expiry.
            bridge.set_polling_queue(false);
            bridge.check_health();
        }
    }
}

fn run_vsync_loop(
    api: WlApi,
    bridge: Arc<PhaseBridge>,
    rate: impl FnOnce() -> Option<u32>,
    handshake_timeout: Duration,
    connect: Box<dyn FnOnce(&WlApi) -> *mut WlDisplay + Send>,
    stop: Arc<StopSignal>,
) {
    let _exit_guard = VsyncExitGuard {
        bridge: bridge.clone(),
        stop: stop.clone(),
    };

    let Some(target_rate_x100) = rate() else {
        return;
    };
    if stop.is_stopped() {
        return;
    }
    let dpy = connect(&api);
    if dpy.is_null() {
        logf!("phase lock: could not connect to Wayland display");
        return;
    }

    let state = RefCell::new(LoopState {
        api: &api,
        bridge,
        estimator: VsyncEstimator::new(target_rate_x100),
        stop: stop.clone(),
        compositor: null_mut(),
        surface: null_mut(),
        sync_cb: null_mut(),
        sync_done: false,
        pending_cb: null_mut(),
        logged_ready: false,
        matched: false,
        last_lock: Instant::now(),
        unmatched_ticks: 0,
    });
    // Use one stable pointer for every listener. Dispatch borrows only the external
    // API and stop signal, never the state the callbacks mutate synchronously.
    let data = ptr::from_ref(&state).cast_mut().cast();

    // Opcode 1 = `wl_display.get_registry` ("n").
    let mut reg_args = [WlArgument { o: null_mut() }];
    let registry =
        unsafe { (api.marshal_array_ctor)(dpy.cast(), 1, reg_args.as_mut_ptr(), api.i_registry) };
    if registry.is_null() {
        unsafe { (api.disconnect)(dpy) };
        return;
    }

    let wl_fd = unsafe { (api.get_fd)(dpy) };
    if wl_fd < 0 {
        unsafe {
            (api.destroy)(registry);
            (api.disconnect)(dpy);
        }
        return;
    }

    // Cancellable registry handshake with a deadline (`wl_display.sync`, opcode 0), replacing
    // blocking `wl_display_roundtrip` so a silent compositor can never hang stream stop.
    unsafe {
        let listener = ptr::addr_of!(REGISTRY_LISTENER).cast();
        (api.add_listener)(registry, listener, data);
        let mut sync_args = [WlArgument { o: null_mut() }];
        let sync_cb =
            (api.marshal_array_ctor)(dpy.cast(), 0, sync_args.as_mut_ptr(), api.i_callback);
        if !sync_cb.is_null() {
            let sync_listener = ptr::addr_of!(SYNC_LISTENER).cast();
            (api.add_listener)(sync_cb, sync_listener, data);
            state.borrow_mut().sync_cb = sync_cb;
        }
    }

    if !state.borrow().sync_cb.is_null() {
        let deadline = Instant::now() + handshake_timeout;
        while !state.borrow().sync_done && !stop.is_stopped() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                logf!("phase lock: Wayland registry handshake timed out");
                break;
            }
            let step = unsafe { poll_once(&api, dpy, wl_fd, &stop, remaining.min(POLL_SLICE)) };
            match step {
                PollStep::Dispatched | PollStep::Timeout => {}
                PollStep::Stopped => break,
                PollStep::Disconnected => {
                    logf!("phase lock: Wayland display disconnected during handshake");
                    break;
                }
            }
        }
    }

    {
        let mut state = state.borrow_mut();
        if state.sync_done && !state.compositor.is_null() && !stop.is_stopped() {
            // Opcode 0 = `wl_compositor.create_surface` ("n").
            let mut surf_args = [WlArgument { o: null_mut() }];
            state.surface = unsafe {
                (api.marshal_array_ctor)(state.compositor, 0, surf_args.as_mut_ptr(), api.i_surface)
            };
            state.last_lock = Instant::now();
            request_frame(&mut state, data);
        }
    }

    if !state.borrow().surface.is_null() && !stop.is_stopped() {
        let mut logged_wait = false;
        while !stop.is_stopped() {
            {
                let state = state.borrow();
                let waiting = state.last_lock.elapsed() > DEFAULT_HANDSHAKE_TIMEOUT;
                if waiting && !state.matched {
                    logf!("phase lock: no matching display callbacks, returning to normal polling");
                    break;
                }
                // A display that matched before can go quiet or uneven for a while. The clock has
                // expired, so the PC is released and polling is normal until it matches again.
                if waiting && !logged_wait {
                    logf!(
                        "phase lock: display callbacks stopped matching ({} came), waiting for them",
                        state.unmatched_ticks
                    );
                }
                logged_wait = waiting;
            }
            let step = unsafe { poll_once(&api, dpy, wl_fd, &stop, POLL_SLICE) };
            match step {
                PollStep::Dispatched => {}
                PollStep::Timeout => {
                    // Expire stale VSync / queue sources promptly even during a video pause.
                    state.borrow().bridge.check_health();
                }
                PollStep::Stopped => break,
                PollStep::Disconnected => {
                    logf!("phase lock: Wayland display disconnected");
                    break;
                }
            }
        }
    } else if !stop.is_stopped() && state.borrow().sync_done {
        logf!("phase lock: Wayland compositor or surface unavailable");
    }

    let state = state.borrow();
    // SAFETY: tear down proxies in reverse creation order before disconnecting the display.
    unsafe {
        if !state.pending_cb.is_null() {
            (api.destroy)(state.pending_cb);
        }
        if !state.sync_cb.is_null() {
            (api.destroy)(state.sync_cb);
        }
        if !state.surface.is_null() {
            (api.destroy)(state.surface);
        }
        if !state.compositor.is_null() {
            (api.destroy)(state.compositor);
        }
        (api.destroy)(registry);
        (api.disconnect)(dpy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn only_a_matching_explicit_output_rate_can_arm_the_sampler() {
        let mut config = super::super::PhaseConfig {
            stream_fps: 120,
            screen_rate_x100: 12000,
        };
        for answer in [
            r#"{"configs":{"tv.hw.supportFrc":true}}"#,
            r#"{"configs":{"tv.hw.SoCOutputFrameRate":"60"}}"#,
            r#"{"configs":{"tv.hw.SoCOutputFrameRate":"60Hz"}}"#,
            r#"{"configs":{"tv.hw.SoCOutputFrameRate":"Hz"}}"#,
            r#"{"configs":{"tv.hw.SoCOutputFrameRate":"100_120Hz"}}"#,
            r#"{"returnValue":false,"configs":{"tv.hw.SoCOutputFrameRate":"120"}}"#,
        ] {
            assert_eq!(output_rate(answer.as_bytes(), config), None);
        }
        assert_eq!(
            output_rate(
                br#"{"configs":{"tv.hw.SoCOutputFrameRate":"119.88"}}"#,
                config
            ),
            Some(11988)
        );
        // An LG C1 (webOS 6.5.3) answers with the unit.
        assert_eq!(
            output_rate(
                br#"{"configs":{"tv.hw.SoCOutputFrameRate":"120Hz"}}"#,
                config
            ),
            Some(12000)
        );
        config.screen_rate_x100 = 6000;
        assert_eq!(
            output_rate(br#"{"configs":{"tv.hw.SoCOutputFrameRate":60}}"#, config),
            None
        );
        config.stream_fps = 60;
        assert_eq!(
            output_rate(
                br#"{"configs":{"tv.hw.SoCOutputFrameRate":"59.94"}}"#,
                config
            ),
            Some(5994)
        );
    }

    #[test]
    fn full_display_backlog_is_an_immediate_fallback() {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("nightjar-wl-{}", std::process::id()));
        let server = UnixListener::bind(&path).unwrap();
        // SAFETY: server owns a listening socket for the duration of this call.
        assert_eq!(unsafe { libc::listen(server.as_raw_fd(), 0) }, 0);
        let _first = connect_socket(&path).unwrap();
        let start = Instant::now();
        assert!(connect_socket(&path).is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
        std::fs::remove_file(path).unwrap();
    }
}
