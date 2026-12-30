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

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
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

type FnConnect = unsafe extern "C" fn(*const c_char) -> *mut WlDisplay;
#[cfg(test)]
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
    connect: FnConnect,
    #[cfg(test)]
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
                connect: sym!(b"wl_display_connect\0"),
                #[cfg(test)]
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

    #[cfg(test)]
    pub(super) unsafe fn connect_fd(&self, fd: c_int) -> *mut WlDisplay {
        // SAFETY: caller passes a valid connected Wayland socket fd whose ownership transfers to
        // libwayland on success.
        unsafe { (self.connect_to_fd)(fd) }
    }
}

/// Number of uniformly stratified phase bins across one video refresh period (~50 Hz sampling =
/// ~25 samples per 500 ms report window, ~1% of one core).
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

struct LoopState {
    api: WlApi,
    bridge: Arc<PhaseBridge>,
    estimator: VsyncEstimator,
    stop: Arc<StopSignal>,
    compositor: *mut WlProxy,
    surface: *mut WlProxy,
    sync_cb: *mut WlProxy,
    sync_done: bool,
    pending_cb: *mut WlProxy,
    logged_ready: bool,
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
    let state = unsafe { &mut *data.cast::<LoopState>() };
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
    let state = unsafe { &mut *data.cast::<LoopState>() };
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
    let state = unsafe { &mut *data.cast::<LoopState>() };
    let now = state.bridge.now_ns();
    if state.pending_cb == callback {
        state.pending_cb = null_mut();
    }
    unsafe { (state.api.destroy)(callback) };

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
            state.bridge.update_clock(clock);
        }
        TickOutcome::Lost => {
            state.logged_ready = false;
            state.bridge.clear_clock();
        }
        TickOutcome::Acquiring | TickOutcome::Ignored => {}
    }

    if !state.stop.is_stopped() {
        request_frame(state);
    }
}

fn request_frame(state: &mut LoopState) {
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
            (state.api.add_listener)(cb, listener, ptr::from_mut(state).cast());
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
        target_rate_x100: u32,
        on_queue_sample: Arc<dyn Fn(i32, u64) + Send + Sync>,
    ) -> Option<Self> {
        let api = match WlApi::load() {
            Ok(api) => api,
            Err(e) => {
                logf!("phase lock: Wayland unavailable ({e})");
                return None;
            }
        };
        let connect = Box::new(|api: &WlApi| {
            // SAFETY: `wl_display_connect(NULL)` uses `WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR`.
            unsafe { (api.connect)(null()) }
        });
        let read_queue: Arc<dyn Fn() -> Option<i32> + Send + Sync> =
            Arc::new(|| ndl::ndl().ok().and_then(|n| n.render_buffer()));
        Self::start_with(
            api,
            bridge,
            target_rate_x100,
            DEFAULT_HANDSHAKE_TIMEOUT,
            connect,
            read_queue,
            on_queue_sample,
        )
    }

    pub(super) fn start_with(
        api: WlApi,
        bridge: Arc<PhaseBridge>,
        target_rate_x100: u32,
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
                    target_rate_x100,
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
                let _ = vsync_thread.join();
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
        if let Some(thread) = self.vsync_thread.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.qpoll_thread.take() {
            let _ = thread.join();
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
        if let Some(depth) = sample {
            let took = nightjar_core::session::now_us().saturating_sub(asked);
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
    target_rate_x100: u32,
    handshake_timeout: Duration,
    connect: Box<dyn FnOnce(&WlApi) -> *mut WlDisplay + Send>,
    stop: Arc<StopSignal>,
) {
    let _exit_guard = VsyncExitGuard {
        bridge: bridge.clone(),
        stop: stop.clone(),
    };

    let dpy = connect(&api);
    if dpy.is_null() {
        logf!("phase lock: could not connect to Wayland display");
        return;
    }

    let mut state = Box::new(LoopState {
        api,
        bridge,
        estimator: VsyncEstimator::new(target_rate_x100),
        stop,
        compositor: null_mut(),
        surface: null_mut(),
        sync_cb: null_mut(),
        sync_done: false,
        pending_cb: null_mut(),
        logged_ready: false,
    });

    // Opcode 1 = `wl_display.get_registry` ("n").
    let mut reg_args = [WlArgument { o: null_mut() }];
    let registry = unsafe {
        (state.api.marshal_array_ctor)(dpy.cast(), 1, reg_args.as_mut_ptr(), state.api.i_registry)
    };
    if registry.is_null() {
        unsafe { (state.api.disconnect)(dpy) };
        return;
    }

    let wl_fd = unsafe { (state.api.get_fd)(dpy) };
    if wl_fd < 0 {
        unsafe {
            (state.api.destroy)(registry);
            (state.api.disconnect)(dpy);
        }
        return;
    }

    // Cancellable registry handshake with a deadline (`wl_display.sync`, opcode 0), replacing
    // blocking `wl_display_roundtrip` so a silent compositor can never hang stream stop.
    unsafe {
        let listener = ptr::addr_of!(REGISTRY_LISTENER).cast();
        (state.api.add_listener)(registry, listener, ptr::from_mut(&mut *state).cast());
        let mut sync_args = [WlArgument { o: null_mut() }];
        let sync_cb = (state.api.marshal_array_ctor)(
            dpy.cast(),
            0,
            sync_args.as_mut_ptr(),
            state.api.i_callback,
        );
        if !sync_cb.is_null() {
            let sync_listener = ptr::addr_of!(SYNC_LISTENER).cast();
            (state.api.add_listener)(sync_cb, sync_listener, ptr::from_mut(&mut *state).cast());
            state.sync_cb = sync_cb;
        }
    }

    if !state.sync_cb.is_null() {
        let deadline = Instant::now() + handshake_timeout;
        while !state.sync_done && !state.stop.is_stopped() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                logf!("phase lock: Wayland registry handshake timed out");
                break;
            }
            let step = unsafe {
                poll_once(
                    &state.api,
                    dpy,
                    wl_fd,
                    &state.stop,
                    remaining.min(POLL_SLICE),
                )
            };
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

    if state.sync_done && !state.compositor.is_null() && !state.stop.is_stopped() {
        // Opcode 0 = `wl_compositor.create_surface` ("n").
        let mut surf_args = [WlArgument { o: null_mut() }];
        state.surface = unsafe {
            (state.api.marshal_array_ctor)(
                state.compositor,
                0,
                surf_args.as_mut_ptr(),
                state.api.i_surface,
            )
        };
    }

    if !state.surface.is_null() && !state.stop.is_stopped() {
        request_frame(&mut state);
        while !state.stop.is_stopped() {
            let step = unsafe { poll_once(&state.api, dpy, wl_fd, &state.stop, POLL_SLICE) };
            match step {
                PollStep::Dispatched => {}
                PollStep::Timeout => {
                    // Expire stale VSync / queue sources promptly even during a video pause.
                    state.bridge.check_health();
                }
                PollStep::Stopped => break,
                PollStep::Disconnected => {
                    logf!("phase lock: Wayland display disconnected");
                    break;
                }
            }
        }
    } else if !state.stop.is_stopped() && state.sync_done {
        logf!("phase lock: Wayland compositor or surface unavailable");
    }

    // SAFETY: tear down proxies in reverse creation order before disconnecting the display.
    unsafe {
        if !state.pending_cb.is_null() {
            (state.api.destroy)(state.pending_cb);
        }
        if !state.sync_cb.is_null() {
            (state.api.destroy)(state.sync_cb);
        }
        if !state.surface.is_null() {
            (state.api.destroy)(state.surface);
        }
        if !state.compositor.is_null() {
            (state.api.destroy)(state.compositor);
        }
        (state.api.destroy)(registry);
        (state.api.disconnect)(dpy);
    }
}
