//! Crystal-locked Wayland `wl_surface.frame` clock and stratified NDL render-buffer sampler.
//!
//! Opens `libwayland-client.so.0` at run time (no build-time Wayland SDK dependency) on its own
//! `wl_display` connection in a background thread so it never contends with SDL's display, never
//! attaches a GPU buffer, and never blocks the main/input thread.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use libloading::Library;

use super::{PhaseBridge, VsyncEstimator};
use crate::logf;
use crate::ndl;

#[repr(C)]
struct WlDisplay {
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
type FnDisconnect = unsafe extern "C" fn(*mut WlDisplay);
type FnRoundtrip = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnDispatch = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnFlush = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
type FnGetFd = unsafe extern "C" fn(*mut WlDisplay) -> c_int;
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

struct WlApi {
    connect: FnConnect,
    disconnect: FnDisconnect,
    roundtrip: FnRoundtrip,
    dispatch: FnDispatch,
    flush: FnFlush,
    get_fd: FnGetFd,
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
    fn load() -> Result<Self, String> {
        // SAFETY: standard system libwayland-client.so.0 exports with stable Wayland 1.x ABI.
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
                disconnect: sym!(b"wl_display_disconnect\0"),
                roundtrip: sym!(b"wl_display_roundtrip\0"),
                dispatch: sym!(b"wl_display_dispatch\0"),
                flush: sym!(b"wl_display_flush\0"),
                get_fd: sym!(b"wl_display_get_fd\0"),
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
}

/// Number of uniformly stratified phase bins across one video refresh period (~50 Hz sampling =
/// ~25 samples per 500 ms report window, ~1% of one core).
const STRATA: u32 = 25;
/// Target spacing between stratified `render_buffer` queries (20 ms ≈ 50 Hz).
const QUEUE_POLL_STEP_NS: i64 = 20_000_000;

struct LoopState {
    api: WlApi,
    bridge: Arc<PhaseBridge>,
    estimator: VsyncEstimator,
    stop: Arc<AtomicBool>,
    compositor: *mut WlProxy,
    surface: *mut WlProxy,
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

    if let Some(clock) = state.estimator.on_tick(now) {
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

    if !state.stop.load(Ordering::Relaxed) {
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

/// Handle to the running `wl-vsync` and `ndl-qpoll` background threads.
pub struct WaylandVsync {
    stop: Arc<AtomicBool>,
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

        let stop = Arc::new(AtomicBool::new(false));
        let stop_vsync = stop.clone();
        let bridge_vsync = bridge.clone();
        let vsync_thread = thread::Builder::new()
            .name("wl-vsync".into())
            .spawn(move || run_vsync_loop(api, bridge_vsync, target_rate_x100, stop_vsync))
            .ok()?;

        let stop_qpoll = stop.clone();
        let qpoll_thread = thread::Builder::new()
            .name("ndl-qpoll".into())
            .spawn(move || run_qpoll_loop(bridge, stop_qpoll, on_queue_sample))
            .ok();

        Some(Self {
            stop,
            vsync_thread: Some(vsync_thread),
            qpoll_thread,
        })
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.vsync_thread.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.qpoll_thread.take() {
            let _ = thread.join();
        }
    }
}

/// Samples `NDL_DirectVideoGetRenderBufferLength()` on its own thread at stratified phase offsets
/// across the display refresh period, so blocking NDL IPC (1–20 ms spikes) can never delay
/// `wl-vsync` timestamping.
fn run_qpoll_loop(
    bridge: Arc<PhaseBridge>,
    stop: Arc<AtomicBool>,
    on_queue_sample: Arc<dyn Fn(i32, u64) + Send + Sync>,
) {
    let mut stratum: u32 = 0;
    while !stop.load(Ordering::Acquire) {
        let Some(clock) = bridge.latest_clock() else {
            thread::sleep(std::time::Duration::from_millis(20));
            continue;
        };
        let period = clock.period_ns.max(1);
        let target_phase = (i64::from(stratum) * period) / i64::from(STRATA);
        stratum = (stratum + 1) % STRATA;

        // Sleep ~33 ms and land on `anchor_ns + k * period + target_phase`.
        let now = bridge.now_ns();
        let base = now + QUEUE_POLL_STEP_NS;
        let cur_phase = (base - clock.anchor_ns).rem_euclid(period);
        let extra = (target_phase - cur_phase).rem_euclid(period);
        let sleep_ns = (QUEUE_POLL_STEP_NS + extra).clamp(1_000_000, 60_000_000);
        thread::sleep(std::time::Duration::from_nanos(sleep_ns as u64));

        if stop.load(Ordering::Acquire) {
            break;
        }
        if let Ok(ndl) = ndl::ndl() {
            let asked = nightjar_core::session::now_us();
            if let Some(depth) = ndl.render_buffer() {
                let took = nightjar_core::session::now_us().saturating_sub(asked);
                bridge.push_queue(depth);
                on_queue_sample(depth, took);
            }
        }
    }
}

fn run_vsync_loop(
    api: WlApi,
    bridge: Arc<PhaseBridge>,
    target_rate_x100: u32,
    stop: Arc<AtomicBool>,
) {
    // SAFETY: `wl_display_connect(NULL)` uses `WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR`.
    let dpy = unsafe { (api.connect)(null()) };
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

    unsafe {
        let listener = ptr::addr_of!(REGISTRY_LISTENER).cast();
        (state.api.add_listener)(registry, listener, ptr::from_mut(&mut *state).cast());
        (state.api.roundtrip)(dpy);
    }

    if !state.compositor.is_null() {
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

    if !state.surface.is_null() {
        request_frame(&mut state);
        unsafe { (state.api.flush)(dpy) };
        let fd = unsafe { (state.api.get_fd)(dpy) };

        while !state.stop.load(Ordering::Acquire) {
            let ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 20_000_000,
            };
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: valid pollfd and timespec; wakes immediately on every `wl_surface.frame`.
            let rc = unsafe { libc::ppoll(&mut pfd, 1, &ts, null()) };
            if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                if unsafe { (state.api.dispatch)(dpy) } < 0 {
                    break;
                }
                if unsafe { (state.api.flush)(dpy) } < 0 {
                    break;
                }
            } else if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EINTR) {
                    break;
                }
            }
        }
    } else {
        logf!("phase lock: Wayland compositor or surface unavailable");
    }

    // SAFETY: tear down proxies in reverse creation order before disconnecting the display.
    unsafe {
        if !state.pending_cb.is_null() {
            (state.api.destroy)(state.pending_cb);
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
