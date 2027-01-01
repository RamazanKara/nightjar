//! C-ABI exports of `nightjar-tizen-wasm` called by `tizen-wasm-runtime.js`.

use std::cell::RefCell;

#[cfg(target_arch = "wasm32")]
use crate::emss::EmssLatencyMode;
#[cfg(target_arch = "wasm32")]
use crate::platform::wasm_host::WasmMediaDecoder;
#[cfg(target_arch = "wasm32")]
use crate::video_pipeline::VideoStream;

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
    #[cfg(target_arch = "wasm32")]
    static VIDEO_STREAM: RefCell<Option<VideoStream<WasmMediaDecoder>>> = const { RefCell::new(None) };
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

/// Feeds one raw GameStream RTP/FEC UDP video datagram into `VideoReceiver`.
///
/// # Safety
/// `ptr` must point to `len` readable bytes in WASM linear memory.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nj_video_push_datagram(
    ptr: *const u8,
    len: usize,
    now_us: u64,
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
        stream.push_datagram(datagram, now_us);
        0
    })
}

/// Expires any pending reorder hold in `VideoReceiver` at `now_us`.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nj_video_expire_reorder(now_us: u64) -> i32 {
    VIDEO_STREAM.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(stream) = guard.as_mut() else {
            return -1;
        };
        stream.expire_reorder(now_us);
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
