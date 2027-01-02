//! C-ABI exports of `nightjar-tizen-wasm` called by `tizen-wasm-runtime.js`.

use std::cell::RefCell;

#[cfg(target_arch = "wasm32")]
use crate::audio_pipeline::AudioPipeline;
#[cfg(target_arch = "wasm32")]
use crate::discovery::{DiscoveryConfig, DiscoverySession};
#[cfg(target_arch = "wasm32")]
use crate::emss::EmssLatencyMode;
#[cfg(target_arch = "wasm32")]
use crate::platform::wasm_host::{WasmMediaDecoder, WasmSockets};
#[cfg(target_arch = "wasm32")]
use crate::stream_session::{StreamSession, StreamStartConfig};
#[cfg(target_arch = "wasm32")]
use crate::video_pipeline::VideoStream;

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
    #[cfg(target_arch = "wasm32")]
    static VIDEO_STREAM: RefCell<Option<VideoStream<WasmMediaDecoder>>> = const { RefCell::new(None) };
    #[cfg(target_arch = "wasm32")]
    static AUDIO_BENCH: RefCell<Option<AudioPipeline>> = const { RefCell::new(None) };
    #[cfg(target_arch = "wasm32")]
    static LIVE_SESSION: RefCell<Option<StreamSession<WasmSockets, WasmMediaDecoder>>> = const { RefCell::new(None) };
    #[cfg(target_arch = "wasm32")]
    static DISCOVERY: RefCell<Option<DiscoverySession<WasmSockets>>> = const { RefCell::new(None) };
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn set_last_error(msg: impl Into<String>) {
    LAST_ERROR.with(|slot| *slot.borrow_mut() = msg.into());
}

#[cfg(target_arch = "wasm32")]
fn clear_last_error() {
    LAST_ERROR.with(|slot| slot.borrow_mut().clear());
}

/// Allocates a linear-memory buffer for the JS host to write inputs into.
#[unsafe(no_mangle)]
pub extern "C" fn nj_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Frees a buffer previously allocated by [`nj_alloc`].
///
/// # Safety
/// `ptr` and `len` must match an allocation previously returned by [`nj_alloc`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        // SAFETY: caller passes back the exact pointer and capacity from `nj_alloc`.
        unsafe {
            drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
        }
    }
}

/// Copies the last error UTF-8 bytes into `out_ptr[..out_cap]`, returning byte count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_last_error(out_ptr: *mut u8, out_cap: usize) -> usize {
    LAST_ERROR.with(|slot| {
        let err = slot.borrow();
        let bytes = err.as_bytes();
        let n = bytes.len().min(out_cap);
        if n > 0 && !out_ptr.is_null() {
            // SAFETY: caller provides writable buffer of at least `out_cap` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, n);
            }
        }
        n
    })
}

/// Writes engine version and crate metadata JSON into `out_ptr[..out_cap]`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_engine_info_json(out_ptr: *mut u8, out_cap: usize) -> usize {
    let json = serde_json::json!({
        "crate": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "target": if cfg!(target_arch = "wasm32") { "wasm32-wasip1" } else { "native" },
        "default_http_port": nightjar_policy::http::DEFAULT_HTTP_PORT,
        "default_https_port": nightjar_policy::http::DEFAULT_HTTPS_PORT,
        "emss_setup_timeout_ms": crate::emss::EMSS_SETUP_TIMEOUT_MS,
    })
    .to_string();
    let bytes = json.as_bytes();
    let n = bytes.len().min(out_cap);
    if n > 0 && !out_ptr.is_null() {
        // SAFETY: caller provides writable buffer of at least `out_cap` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, n);
        }
    }
    n
}

/// Hardware probe self-test: exercises WASI `clock_time_get` (monotonic `Instant::now()`
/// and realtime `SystemTime::now()`) and `random_get` (`ring::rand::SystemRandom`) inside
/// the TV's Web Worker so the 2-minute probe verifies M69/M76 runtime compatibility directly.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_probe_self_test(out_ptr: *mut u8, out_cap: usize) -> i32 {
    use ring::rand::{SecureRandom, SystemRandom};
    clear_last_error();
    let t0 = std::time::Instant::now();
    let monotonic_ok = t0.elapsed().as_nanos() < u128::MAX;
    let realtime_ok = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .is_ok();
    let mut entropy = [0u8; 16];
    let random_ok = SystemRandom::new().fill(&mut entropy).is_ok()
        && entropy.iter().any(|&b| b != 0);
    let json = serde_json::json!({
        "ok": monotonic_ok && realtime_ok && random_ok,
        "monotonic_ok": monotonic_ok,
        "realtime_ok": realtime_ok,
        "random_ok": random_ok,
    })
    .to_string();
    write_output(json.as_bytes(), out_ptr, out_cap)
}

/// Returns the exact Samsung EMSS video MIME profile/level string from `emss.rs`
/// so JS (`tizen-emss-host.js` / `tv-app.js`) has a single source of truth for
/// `ValidateVideoConfig` and `addVideoTrack`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_select_video_mime(
    video_format: u32,
    width: u32,
    height: u32,
    fps: u32,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    clear_last_error();
    match crate::emss::select_video_mime(video_format, width, height, fps) {
        Ok(mime) => write_output(mime.as_bytes(), out_ptr, out_cap),
        Err(err) => {
            set_last_error(err.to_string());
            -1
        }
    }
}

/// Opens a GameStream video receiver bound to Samsung EMSS via the `"tizen"` imports.
/// Returns `0` on success, `-1` on failure (details in [`nj_last_error`]).
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_video_open(
    video_format: u32,
    width: u32,
    height: u32,
    fps: u32,
    packet_size: u32,
    latency_mode: u32,
) -> i32 {
    clear_last_error();
    VIDEO_STREAM.with(|slot| {
        if let Some(prev) = slot.borrow_mut().take() {
            let _ = prev.close();
        }
        match VideoStream::open(
            WasmMediaDecoder,
            video_format,
            width,
            height,
            fps,
            packet_size as usize,
            EmssLatencyMode::from_u32(latency_mode),
        ) {
            Ok(stream) => {
                *slot.borrow_mut() = Some(stream);
                0
            }
            Err(err) => {
                set_last_error(err.to_string());
                -1
            }
        }
    })
}

#[cfg(target_arch = "wasm32")]
#[inline]
fn f64_to_u64(v: f64) -> u64 {
    if v.is_finite() && v > 0.0 {
        v as u64
    } else {
        0
    }
}

/// Feeds one raw GameStream RTP/FEC UDP video datagram into `VideoReceiver`.
///
/// # Safety
/// `ptr` must point to `len` readable bytes in WASM linear memory.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_video_push_datagram(
    ptr: *const u8,
    len: usize,
    now_us: f64,
) -> i32 {
    if ptr.is_null() || len == 0 {
        set_last_error("empty datagram");
        return -1;
    }
    // SAFETY: caller provides a readable slice in linear memory.
    let datagram = unsafe { std::slice::from_raw_parts(ptr, len) };
    VIDEO_STREAM.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(stream) = guard.as_mut() else {
            set_last_error("video session not open");
            return -1;
        };
        stream.push_datagram(datagram, f64_to_u64(now_us));
        0
    })
}

/// Expires any pending reorder hold in `VideoReceiver` at `now_us`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_video_expire_reorder(now_us: f64) -> i32 {
    VIDEO_STREAM.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(stream) = guard.as_mut() else {
            return -1;
        };
        stream.expire_reorder(f64_to_u64(now_us));
        0
    })
}

/// Writes the current `VideoPipelineStats` JSON into `out_ptr[..out_cap]`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_video_stats_json(out_ptr: *mut u8, out_cap: usize) -> usize {
    VIDEO_STREAM.with(|slot| {
        let guard = slot.borrow();
        let Some(stream) = guard.as_ref() else {
            return 0;
        };
        let json = serde_json::to_string(stream.stats()).unwrap_or_default();
        let bytes = json.as_bytes();
        let n = bytes.len().min(out_cap);
        if n > 0 && !out_ptr.is_null() {
            // SAFETY: caller provides writable buffer of at least `out_cap` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, n);
            }
        }
        n
    })
}

/// Closes the active video session and releases the EMSS source cleanly.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_video_close() -> i32 {
    VIDEO_STREAM.with(|slot| {
        let Some(stream) = slot.borrow_mut().take() else {
            return 0;
        };
        match stream.close() {
            Ok(_) => 0,
            Err(err) => {
                set_last_error(err.to_string());
                -1
            }
        }
    })
}

#[cfg(target_arch = "wasm32")]
fn write_output(bytes: &[u8], out_ptr: *mut u8, out_cap: usize) -> i32 {
    if bytes.len() > out_cap || out_ptr.is_null() {
        set_last_error(format!(
            "output buffer too small ({} needed, {} available)",
            bytes.len(),
            out_cap
        ));
        return -2;
    }
    // SAFETY: caller provides writable buffer of at least `out_cap` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, bytes.len());
    }
    bytes.len() as i32
}

/// Generates a new RSA-2048 X.509 `ClientIdentity` and writes JSON to `out_ptr[..out_cap]`.
/// Returns byte count written on success, or negative on error.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_identity_generate(out_ptr: *mut u8, out_cap: usize) -> i32 {
    clear_last_error();
    let mut probe_entropy = [0u8; 8];
    if let Err(err) = crate::net_http::csprng_fill(&mut probe_entropy) {
        set_last_error(err);
        return -1;
    }
    match nightjar_engine::http::ClientIdentity::generate() {
        Ok(id) => {
            let json = serde_json::json!({
                "unique_id": id.unique_id(),
                "certificate_pem": id.certificate_pem(),
                "private_key_pem": id.private_key_pem(),
            })
            .to_string();
            write_output(json.as_bytes(), out_ptr, out_cap)
        }
        Err(err) => {
            set_last_error(err.to_string());
            -1
        }
    }
}

/// Runs the 5-step Moonlight PIN pairing handshake over `tizentvwasm.SocketsManager`.
/// Takes JSON `PairRequest` in `req_ptr[..req_len]`, writes JSON `PairResponse` to `out_ptr[..out_cap]`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_host_pair(
    req_ptr: *const u8,
    req_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    clear_last_error();
    if req_ptr.is_null() || req_len == 0 {
        set_last_error("empty pair request");
        return -1;
    }
    // SAFETY: caller provides readable slice in WASM memory.
    let raw = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
    let req: crate::net_http::PairRequest = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(err) => {
            set_last_error(format!("invalid pair request JSON: {err}"));
            return -1;
        }
    };
    let mut sockets = crate::platform::wasm_host::WasmSockets;
    match crate::net_http::pair_with_host(&mut sockets, &req) {
        Ok(resp) => {
            let json = serde_json::to_string(&resp).unwrap_or_default();
            write_output(json.as_bytes(), out_ptr, out_cap)
        }
        Err(err) => {
            set_last_error(err);
            -1
        }
    }
}

/// Connects to a paired host over pinned mutual-TLS HTTPS (`/serverinfo`, `/applist`,
/// optional `/launch` + encrypted RTSP `Handshake`) via `tizentvwasm.SocketsManager`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_host_connect(
    req_ptr: *const u8,
    req_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    clear_last_error();
    if req_ptr.is_null() || req_len == 0 {
        set_last_error("empty connect request");
        return -1;
    }
    // SAFETY: caller provides readable slice in WASM memory.
    let raw = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
    let req: crate::net_http::ConnectRequest = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(err) => {
            set_last_error(format!("invalid connect request JSON: {err}"));
            return -1;
        }
    };
    let mut sockets = crate::platform::wasm_host::WasmSockets;
    match crate::net_http::connect_and_handshake(&mut sockets, &req) {
        Ok(resp) => {
            let json = serde_json::to_string(&resp).unwrap_or_default();
            write_output(json.as_bytes(), out_ptr, out_cap)
        }
        Err(err) => {
            set_last_error(err);
            -1
        }
    }
}

/// Fetches raw app cover image bytes (`/appasset`) over pinned mutual-TLS HTTPS.
/// Returns byte count written into `out_ptr[..out_cap]`, or negative on error.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_host_app_asset(
    req_ptr: *const u8,
    req_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    clear_last_error();
    if req_ptr.is_null() || req_len == 0 {
        set_last_error("empty app asset request");
        return -1;
    }
    // SAFETY: caller provides readable slice in WASM linear memory.
    let raw = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
    let req: crate::net_http::AppAssetRequest = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(err) => {
            set_last_error(format!("invalid app asset request JSON: {err}"));
            return -1;
        }
    };
    let mut sockets = crate::platform::wasm_host::WasmSockets;
    match crate::net_http::fetch_app_asset(&mut sockets, &req) {
        Ok(bytes) => write_output(&bytes, out_ptr, out_cap),
        Err(err) => {
            set_last_error(err);
            -1
        }
    }
}

/// Quits the running game on the host (`/cancel`) over pinned mutual-TLS HTTPS.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_host_cancel(
    req_ptr: *const u8,
    req_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    clear_last_error();
    if req_ptr.is_null() || req_len == 0 {
        set_last_error("empty cancel request");
        return -1;
    }
    // SAFETY: caller provides readable slice in WASM linear memory.
    let raw = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
    let req: crate::net_http::CancelRequest = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(err) => {
            set_last_error(format!("invalid cancel request JSON: {err}"));
            return -1;
        }
    };
    let mut sockets = crate::platform::wasm_host::WasmSockets;
    match crate::net_http::cancel_game(&mut sockets, &req) {
        Ok(resp) => {
            let json = serde_json::to_string(&resp).unwrap_or_default();
            write_output(json.as_bytes(), out_ptr, out_cap)
        }
        Err(err) => {
            set_last_error(err);
            -1
        }
    }
}

/// Starts a one-shot discovery pass (mDNS `_nvstream._tcp` + bounded `/24` `/serverinfo`).
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_discover_start(cfg_ptr: *const u8, cfg_len: usize) -> i32 {
    clear_last_error();
    let cfg: DiscoveryConfig = if cfg_ptr.is_null() || cfg_len == 0 {
        DiscoveryConfig::default()
    } else {
        // SAFETY: caller provides readable JSON slice in WASM linear memory.
        let raw = unsafe { std::slice::from_raw_parts(cfg_ptr, cfg_len) };
        match serde_json::from_slice(raw) {
            Ok(v) => v,
            Err(err) => {
                set_last_error(format!("invalid discovery config JSON: {err}"));
                return -1;
            }
        }
    };
    DISCOVERY.with(|slot| {
        if let Some(mut prev) = slot.borrow_mut().take() {
            prev.stop();
        }
        *slot.borrow_mut() = Some(DiscoverySession::start(WasmSockets, &cfg));
    });
    0
}

/// Advances the active one-shot discovery pass by one small group and writes JSON
/// `DiscoveryStepResult` to `out_ptr[..out_cap]`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_discover_step(now_ms: f64, out_ptr: *mut u8, out_cap: usize) -> i32 {
    clear_last_error();
    DISCOVERY.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            let empty = r#"{"done":true,"scanned":0,"total":0,"mdns_mode":"none","newly_found":[]}"#;
            return write_output(empty.as_bytes(), out_ptr, out_cap);
        };
        let res = session.step(f64_to_u64(now_ms));
        let done = res.done;
        let json = serde_json::to_string(&res).unwrap_or_default();
        if done {
            *guard = None;
        }
        write_output(json.as_bytes(), out_ptr, out_cap)
    })
}

/// Cancels any active discovery pass immediately and releases its sockets.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_discover_stop() -> i32 {
    DISCOVERY.with(|slot| {
        if let Some(mut session) = slot.borrow_mut().take() {
            session.stop();
        }
    });
    0
}

/// Starts a full live streaming session (UDP video + UDP audio + Opus decode + ENet control).
/// Takes JSON `StreamStartConfig` in `cfg_ptr[..cfg_len]`. Returns `0` on success, `-1` on error.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_stream_start(
    cfg_ptr: *const u8,
    cfg_len: usize,
    now_us: f64,
) -> i32 {
    clear_last_error();
    if cfg_ptr.is_null() || cfg_len == 0 {
        set_last_error("empty stream start config");
        return -1;
    }
    // SAFETY: caller provides readable JSON slice in WASM linear memory.
    let raw = unsafe { std::slice::from_raw_parts(cfg_ptr, cfg_len) };
    let cfg: StreamStartConfig = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(err) => {
            set_last_error(format!("invalid stream start config JSON: {err}"));
            return -1;
        }
    };
    LIVE_SESSION.with(|slot| {
        if let Some(mut prev) = slot.borrow_mut().take() {
            prev.stop();
        }
        match StreamSession::start(WasmSockets, WasmMediaDecoder, &cfg, f64_to_u64(now_us)) {
            Ok(session) => {
                *slot.borrow_mut() = Some(session);
                0
            }
            Err(err) => {
                set_last_error(err);
                -1
            }
        }
    })
}

/// Advances the active streaming session (ENet control, input send, UDP video/audio drain).
/// Returns state code: 0=connecting, 1=streaming, 2=paused, 3=host_gone, 4=closed, -1=none.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_tick(now_us: f64) -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        match session.tick(f64_to_u64(now_us)) {
            crate::stream_session::StreamState::Connecting => 0,
            crate::stream_session::StreamState::Streaming => 1,
            crate::stream_session::StreamState::Paused => 2,
            crate::stream_session::StreamState::HostGone => 3,
            crate::stream_session::StreamState::Closed => 4,
        }
    })
}

/// Pauses the active streaming session when the Samsung TV hides the app.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_pause() -> i32 {
    clear_last_error();
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        match session.pause() {
            Ok(()) => 0,
            Err(err) => {
                set_last_error(err);
                -1
            }
        }
    })
}

/// Resumes the active streaming session when the Samsung TV restores visibility.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_resume(now_us: f64) -> i32 {
    clear_last_error();
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        match session.resume(f64_to_u64(now_us)) {
            Ok(()) => 0,
            Err(err) => {
                set_last_error(err);
                -1
            }
        }
    })
}

/// Requests an IDR keyframe over ENet control.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_request_idr() -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        session.request_idr();
        0
    })
}

/// Cleanly disconnects and closes all sockets and EMSS tracks.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_stop() -> i32 {
    LIVE_SESSION.with(|slot| {
        if let Some(mut session) = slot.borrow_mut().take() {
            session.stop();
        }
        0
    })
}

/// Writes JSON `StreamSessionStats` into `out_ptr[..out_cap]`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_stream_stats_json(out_ptr: *mut u8, out_cap: usize) -> i32 {
    LIVE_SESSION.with(|slot| {
        let guard = slot.borrow();
        let Some(session) = guard.as_ref() else {
            return 0;
        };
        let json = serde_json::to_string(&session.stats()).unwrap_or_default();
        write_output(json.as_bytes(), out_ptr, out_cap)
    })
}

/// Drains pending `StreamEvent`s (rumble, HDR, first_picture, host_gone, state) as JSON array.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_stream_drain_events(out_ptr: *mut u8, out_cap: usize) -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return write_output(b"[]", out_ptr, out_cap);
        };
        let events = session.drain_events();
        let json = serde_json::to_string(&events).unwrap_or_else(|_| "[]".to_owned());
        write_output(json.as_bytes(), out_ptr, out_cap)
    })
}

/// Queues a controller/gamepad state packet onto the ENet control stream.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_send_gamepad(
    number: u32,
    active_mask: u32,
    buttons: u32,
    left_trigger: u32,
    right_trigger: u32,
    left_x: i32,
    left_y: i32,
    right_x: i32,
    right_y: i32,
) -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        session.offer_input(nightjar_gamestream::input::InputEvent::Controller {
            number: number as u16,
            active_mask: active_mask as u16,
            buttons,
            left_trigger: left_trigger.min(255) as u8,
            right_trigger: right_trigger.min(255) as u8,
            left_stick: (left_x.clamp(i16::MIN as i32, i16::MAX as i32) as i16, left_y.clamp(i16::MIN as i32, i16::MAX as i32) as i16),
            right_stick: (right_x.clamp(i16::MIN as i32, i16::MAX as i32) as i16, right_y.clamp(i16::MIN as i32, i16::MAX as i32) as i16),
        });
        0
    })
}

/// Queues a keyboard or Samsung TV remote key event onto the ENet control stream.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_send_key(key_code: u32, down: u32, modifiers: u32) -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        session.offer_input(nightjar_gamestream::input::InputEvent::Keyboard {
            key_code: key_code as u16,
            down: down != 0,
            modifiers: modifiers as u8,
            flags: 0,
        });
        0
    })
}

/// Queues a relative mouse move onto the ENet control stream.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_send_mouse_move(dx: i32, dy: i32) -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        session.offer_input(nightjar_gamestream::input::InputEvent::MouseMove {
            dx: dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            dy: dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        });
        0
    })
}

/// Queues a mouse button press/release onto the ENet control stream.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_stream_send_mouse_button(button: u32, down: u32) -> i32 {
    LIVE_SESSION.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return -1;
        };
        session.offer_input(nightjar_gamestream::input::InputEvent::MouseButton {
            button: button as u8,
            down: down != 0,
        });
        0
    })
}

/// Opens a standalone Opus audio decoder pipeline (2, 6, or 8 channels) for benchmarks
/// and isolated audio playback tests.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_audio_open(channels: u32, packet_duration_ms: u32) -> i32 {
    clear_last_error();
    AUDIO_BENCH.with(|slot| match AudioPipeline::new(channels, packet_duration_ms, None) {
        Ok(pipe) => {
            *slot.borrow_mut() = Some(pipe);
            0
        }
        Err(err) => {
            set_last_error(err);
            -1
        }
    })
}

/// Feeds a raw Opus packet (or 0-length slice for PLC) into the standalone audio decoder
/// and appends the resulting S16LE PCM directly to EMSS. Returns PCM byte count or `-1`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_audio_decode_opus(
    ptr: *const u8,
    len: usize,
    pts_sec: f64,
    duration_sec: f64,
) -> i32 {
    let slice = if ptr.is_null() || len == 0 {
        &[][..]
    } else {
        // SAFETY: caller provides readable slice in WASM linear memory.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    AUDIO_BENCH.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(pipe) = guard.as_mut() else {
            set_last_error("audio pipeline not open");
            return -1;
        };
        match pipe.decode_raw_opus(slice) {
            Ok(pcm) => {
                let mut dec = WasmMediaDecoder;
                let _ = crate::platform::TizenMediaDecoder::append_audio_packet(
                    &mut dec,
                    pts_sec,
                    duration_sec,
                    pcm,
                );
                pcm.len() as i32
            }
            Err(err) => {
                set_last_error(err);
                -1
            }
        }
    })
}

/// Encodes one synthetic 48 kHz Opus packet of `channels` (2 or 6) and `frame_samples`
/// (e.g., 240 for 5 ms) into `out_ptr[..out_cap]`. Gated behind Cargo feature `bench`
/// so `OpusEncoder` / `OpusMSEncoder` are never packaged into the release TV `.wgt`.
#[cfg(all(target_arch = "wasm32", feature = "bench"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_bench_make_opus_packet(
    channels: u32,
    frame_samples: u32,
    out_ptr: *mut u8,
    out_cap: usize,
) -> i32 {
    let ch = channels as usize;
    let frame = frame_samples as usize;
    let mut pcm = vec![0.0f32; frame * ch];
    for i in 0..frame {
        let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.35;
        for c in 0..ch {
            pcm[i * ch + c] = s;
        }
    }
    let encoded: Result<Vec<u8>, String> = if ch <= 2 {
        rusty_opus::OpusEncoder::new(48_000, ch, rusty_opus::Application::Audio)
            .and_then(|mut enc| {
                enc.bitrate_bps = 96_000;
                let mut buf = vec![0u8; 1024];
                let n = enc.encode(&pcm, frame, &mut buf)?;
                buf.truncate(n);
                Ok(buf)
            })
            .map_err(|e| format!("{e:?}"))
    } else {
        rusty_opus::multistream::OpusMSEncoder::new(48_000, ch, 1, rusty_opus::Application::Audio)
            .and_then(|mut enc| {
                enc.set_bitrate(256_000);
                enc.encode(&pcm, frame)
            })
            .map_err(|e| format!("{e:?}"))
    };
    match encoded {
        Ok(bytes) => write_output(&bytes, out_ptr, out_cap),
        Err(err) => {
            set_last_error(err);
            -1
        }
    }
}
