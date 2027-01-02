//! Small platform traits decoupling Nightjar's Tizen WebAssembly engine from
//! Samsung's `tizentvwasm` browser globals (`ElementaryMediaStreamSource`,
//! `SideThreadElementaryMediaTrack`, `SocketsManager`), plus the concrete WASM
//! host-import implementations.

use std::io;
#[cfg(target_arch = "wasm32")]
use std::net::IpAddr;
use std::net::{Ipv4Addr, SocketAddr};

use crate::emss::{EmssAudioConfig, EmssError, EmssLatencyMode, EmssPacket, EmssVideoConfig};

/// Poll event bitmask shared between [`TizenSockets::poll_many`] and `tizen-wasm-runtime.js`.
pub const POLL_IN: u16 = 0x0001;
pub const POLL_OUT: u16 = 0x0004;
pub const POLL_ERR: u16 = 0x0008;
pub const POLL_HUP: u16 = 0x0010;

/// Opaque socket handle returned by `tizentvwasm.SocketsManager.create`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SocketHandle(pub i32);

/// Opaque EMSS track handle (`ElementaryMediaTrack.trackId`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TrackHandle(pub i32);

/// Socket address family matching `tizentvwasm.SocketsManager` (`af_inet` / `af_inet6`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SocketFamily {
    Ipv4 = 4,
    Ipv6 = 6,
}

/// Socket transport type matching `tizentvwasm.SocketsManager` (`sock_stream` / `sock_dgram`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SocketKind {
    Tcp = 1,
    Udp = 2,
}

/// Raw TCP/UDP sockets backed by `tizentvwasm.SocketsManager` on the TV and by a
/// loopback bridge in Node/Chromium tests.
pub trait TizenSockets {
    fn create(&mut self, family: SocketFamily, kind: SocketKind, nonblocking: bool)
    -> io::Result<SocketHandle>;
    fn connect(&mut self, handle: SocketHandle, addr: SocketAddr) -> io::Result<()>;
    fn bind(&mut self, handle: SocketHandle, addr: SocketAddr) -> io::Result<()>;
    fn send(&mut self, handle: SocketHandle, data: &[u8]) -> io::Result<usize>;
    fn send_to(&mut self, handle: SocketHandle, data: &[u8], addr: SocketAddr) -> io::Result<usize>;
    fn recv(&mut self, handle: SocketHandle, buf: &mut [u8]) -> io::Result<usize>;
    fn recv_from(&mut self, handle: SocketHandle, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)>;
    fn poll_readable(&mut self, handle: SocketHandle, timeout_ms: i32) -> io::Result<bool>;
    fn set_recv_buffer(&mut self, handle: SocketHandle, bytes: usize) -> io::Result<()>;
    fn set_reuse_addr(&mut self, _handle: SocketHandle) -> io::Result<()> {
        Ok(())
    }
    fn join_multicast_v4(
        &mut self,
        _handle: SocketHandle,
        _multiaddr: Ipv4Addr,
        _interface: Ipv4Addr,
    ) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    fn poll_many(
        &mut self,
        handles: &[(SocketHandle, u16)],
        timeout_ms: i32,
    ) -> io::Result<Vec<u16>> {
        let mut out = vec![0u16; handles.len()];
        for (idx, (h, events)) in handles.iter().enumerate() {
            if (*events & POLL_IN) != 0 && self.poll_readable(*h, timeout_ms)? {
                out[idx] |= POLL_IN;
            }
        }
        Ok(out)
    }
    fn socket_error(&mut self, _handle: SocketHandle) -> io::Result<i32> {
        Ok(0)
    }
    fn close(&mut self, handle: SocketHandle) -> io::Result<()>;
}

/// Monotonic microsecond clock and wall-clock time.
pub trait TizenClock {
    fn monotonic_us(&self) -> u64;
    fn unix_time_secs(&self) -> i64;
    fn sleep_ms(&self, ms: u32);
}

/// Worker/main-thread coordination contract. On Samsung TVs both
/// `SocketsManager` and blocking `SideThreadElementaryMediaTrack.appendPacketSync`
/// must run on a dedicated Web Worker, while lifecycle and stats messages cross
/// to the UI thread.
pub trait TizenThreads {
    fn is_worker_thread(&self) -> bool;
    fn yield_now(&self);
    fn post_event(&self, kind: &str, payload: &str);
}

/// Samsung `ElementaryMediaStreamSource` hardware media decoder sink.
pub trait TizenMediaDecoder {
    fn open_video(
        &mut self,
        config: &EmssVideoConfig,
        audio: Option<&EmssAudioConfig>,
        latency: EmssLatencyMode,
    ) -> Result<TrackHandle, EmssError>;

    fn append_video_packet(
        &mut self,
        handle: TrackHandle,
        packet: &EmssPacket<'_>,
    ) -> Result<(), EmssError>;

    /// Appends interleaved 48 kHz S16LE PCM audio bytes to the EMSS audio track.
    fn append_audio_packet(
        &mut self,
        _pts_sec: f64,
        _duration_sec: f64,
        _pcm_s16le: &[u8],
    ) -> Result<(), EmssError> {
        Ok(())
    }

    /// Flushes queued packets in the EMSS pipeline (e.g., on pause/seek/recovery).
    fn flush(&mut self) -> Result<(), EmssError> {
        Ok(())
    }

    fn session_id(&self, handle: TrackHandle) -> i32;

    fn close(&mut self) -> Result<(), EmssError>;
}

/// Concrete platform implementations backed by the `"tizen"` WASM host imports
/// provided by `client/tizen/app/tizen-wasm-runtime.js`.
#[cfg(target_arch = "wasm32")]
pub mod wasm_host {
    use super::*;

    #[link(wasm_import_module = "tizen")]
    unsafe extern "C" {
        // Use f64 across the JS<->WASM boundary (53-bit exact integer range = 285 years
        // of microseconds) because Chromium M69 (Tizen 5.5) and M76 (Tizen 6.0) lack
        // WASM JS-BigInt integration for i64 imports/exports.
        fn clock_monotonic_us() -> f64;
        fn clock_unix_secs() -> f64;
        fn thread_is_worker() -> i32;
        fn thread_post_event(
            kind_ptr: *const u8,
            kind_len: usize,
            payload_ptr: *const u8,
            payload_len: usize,
        );

        fn sock_create(family: u32, kind: u32, nonblocking: u32) -> i32;
        fn sock_connect(
            handle: i32,
            family: u32,
            addr_ptr: *const u8,
            addr_len: usize,
            port: u32,
        ) -> i32;
        fn sock_bind(
            handle: i32,
            family: u32,
            addr_ptr: *const u8,
            addr_len: usize,
            port: u32,
        ) -> i32;
        fn sock_send(handle: i32, ptr: *const u8, len: usize) -> i32;
        fn sock_send_to(
            handle: i32,
            ptr: *const u8,
            len: usize,
            family: u32,
            addr_ptr: *const u8,
            addr_len: usize,
            port: u32,
        ) -> i32;
        fn sock_recv(handle: i32, ptr: *mut u8, len: usize) -> i32;
        fn sock_recv_from(
            handle: i32,
            ptr: *mut u8,
            len: usize,
            peer_out: *mut u8,
        ) -> i32;
        fn sock_poll_readable(handle: i32, timeout_ms: i32) -> i32;
        fn sock_poll_many(
            handles_ptr: *const i32,
            events_ptr: *const u16,
            revents_ptr: *mut u16,
            count: usize,
            timeout_ms: i32,
        ) -> i32;
        fn sock_set_recv_buffer(handle: i32, bytes: u32) -> i32;
        fn sock_set_reuse_addr(handle: i32) -> i32;
        fn sock_join_multicast_v4(
            handle: i32,
            group_ptr: *const u8,
            iface_ptr: *const u8,
        ) -> i32;
        fn sock_get_error(handle: i32) -> i32;
        fn sock_close(handle: i32) -> i32;

        fn emss_open_video(
            mime_ptr: *const u8,
            mime_len: usize,
            width: u32,
            height: u32,
            fps_num: u32,
            fps_den: u32,
            latency_mode: u32,
            audio_channels: u32,
            audio_sample_rate: u32,
        ) -> i32;
        fn emss_append_video_packet(
            track_handle: i32,
            pts_sec: f64,
            dts_sec: f64,
            duration_sec: f64,
            is_keyframe: u32,
            width: u32,
            height: u32,
            fps_num: u32,
            fps_den: u32,
            session_id: i32,
            data_ptr: *const u8,
            data_len: usize,
        ) -> i32;
        fn emss_append_audio_packet(
            pts_sec: f64,
            duration_sec: f64,
            data_ptr: *const u8,
            data_len: usize,
        ) -> i32;
        fn emss_flush() -> i32;
        fn emss_video_session_id(track_handle: i32) -> i32;
        fn emss_close() -> i32;
    }

    #[derive(Default)]
    pub struct WasmClock;

    impl TizenClock for WasmClock {
        fn monotonic_us(&self) -> u64 {
            // SAFETY: pure host time query returning non-negative integer microseconds in f64.
            let v = unsafe { clock_monotonic_us() };
            if v.is_finite() && v > 0.0 { v as u64 } else { 0 }
        }

        fn unix_time_secs(&self) -> i64 {
            // SAFETY: pure host time query returning Unix epoch seconds in f64.
            let v = unsafe { clock_unix_secs() };
            if v.is_finite() { v as i64 } else { 0 }
        }

        fn sleep_ms(&self, ms: u32) {
            std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
        }
    }

    #[derive(Default)]
    pub struct WasmThreads;

    impl TizenThreads for WasmThreads {
        fn is_worker_thread(&self) -> bool {
            // SAFETY: pure host boolean query.
            unsafe { thread_is_worker() != 0 }
        }

        fn yield_now(&self) {}

        fn post_event(&self, kind: &str, payload: &str) {
            // SAFETY: slices are valid UTF-8 byte ranges for the call duration.
            unsafe {
                thread_post_event(kind.as_ptr(), kind.len(), payload.as_ptr(), payload.len());
            }
        }
    }

    #[derive(Default)]
    pub struct WasmSockets;

    fn encode_addr(addr: SocketAddr) -> (u32, [u8; 16], usize, u32) {
        match addr {
            SocketAddr::V4(v4) => {
                let mut bytes = [0u8; 16];
                bytes[..4].copy_from_slice(&v4.ip().octets());
                (SocketFamily::Ipv4 as u32, bytes, 4, u32::from(v4.port()))
            }
            SocketAddr::V6(v6) => (
                SocketFamily::Ipv6 as u32,
                v6.ip().octets(),
                16,
                u32::from(v6.port()),
            ),
        }
    }

    fn decode_peer(buf: &[u8; 19]) -> SocketAddr {
        let family = buf[0];
        let port = u16::from_be_bytes([buf[1], buf[2]]);
        if family == 6 {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&buf[3..19]);
            SocketAddr::new(IpAddr::V6(octets.into()), port)
        } else {
            let octets = [buf[3], buf[4], buf[5], buf[6]];
            SocketAddr::new(IpAddr::V4(octets.into()), port)
        }
    }

    fn map_errno(code: i32) -> io::Error {
        match -code {
            11 | 115 => io::Error::from(io::ErrorKind::WouldBlock),
            110 => io::Error::from(io::ErrorKind::TimedOut),
            111 => io::Error::from(io::ErrorKind::ConnectionRefused),
            104 => io::Error::from(io::ErrorKind::ConnectionReset),
            32 => io::Error::from(io::ErrorKind::BrokenPipe),
            9 => io::Error::new(io::ErrorKind::InvalidInput, "bad socket descriptor"),
            95 | 38 => io::Error::from(io::ErrorKind::Unsupported),
            other => io::Error::other(format!("tizen socket error ({other})")),
        }
    }

    impl TizenSockets for WasmSockets {
        fn create(
            &mut self,
            family: SocketFamily,
            kind: SocketKind,
            nonblocking: bool,
        ) -> io::Result<SocketHandle> {
            // SAFETY: pure integer FFI call into JS host bridge.
            let rc = unsafe { sock_create(family as u32, kind as u32, u32::from(nonblocking)) };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok(SocketHandle(rc))
            }
        }

        fn connect(&mut self, handle: SocketHandle, addr: SocketAddr) -> io::Result<()> {
            let (family, bytes, len, port) = encode_addr(addr);
            // SAFETY: `bytes[..len]` is valid for the duration of the call.
            let rc = unsafe { sock_connect(handle.0, family, bytes.as_ptr(), len, port) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(()) }
        }

        fn bind(&mut self, handle: SocketHandle, addr: SocketAddr) -> io::Result<()> {
            let (family, bytes, len, port) = encode_addr(addr);
            // SAFETY: `bytes[..len]` is valid for the duration of the call.
            let rc = unsafe { sock_bind(handle.0, family, bytes.as_ptr(), len, port) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(()) }
        }

        fn send(&mut self, handle: SocketHandle, data: &[u8]) -> io::Result<usize> {
            // SAFETY: `data` is readable for `data.len()` bytes.
            let rc = unsafe { sock_send(handle.0, data.as_ptr(), data.len()) };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok(rc as usize)
            }
        }

        fn send_to(
            &mut self,
            handle: SocketHandle,
            data: &[u8],
            addr: SocketAddr,
        ) -> io::Result<usize> {
            let (family, bytes, len, port) = encode_addr(addr);
            // SAFETY: both slices are readable for the call duration.
            let rc = unsafe {
                sock_send_to(
                    handle.0,
                    data.as_ptr(),
                    data.len(),
                    family,
                    bytes.as_ptr(),
                    len,
                    port,
                )
            };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok(rc as usize)
            }
        }

        fn recv(&mut self, handle: SocketHandle, buf: &mut [u8]) -> io::Result<usize> {
            // SAFETY: `buf` is writable for `buf.len()` bytes.
            let rc = unsafe { sock_recv(handle.0, buf.as_mut_ptr(), buf.len()) };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok(rc as usize)
            }
        }

        fn recv_from(
            &mut self,
            handle: SocketHandle,
            buf: &mut [u8],
        ) -> io::Result<(usize, SocketAddr)> {
            let mut peer = [0u8; 19];
            // SAFETY: `buf` and `peer` are writable for their full lengths.
            let rc =
                unsafe { sock_recv_from(handle.0, buf.as_mut_ptr(), buf.len(), peer.as_mut_ptr()) };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok((rc as usize, decode_peer(&peer)))
            }
        }

        fn poll_readable(&mut self, handle: SocketHandle, timeout_ms: i32) -> io::Result<bool> {
            // SAFETY: pure integer FFI call.
            let rc = unsafe { sock_poll_readable(handle.0, timeout_ms) };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok(rc > 0)
            }
        }

        fn set_recv_buffer(&mut self, handle: SocketHandle, bytes: usize) -> io::Result<()> {
            let capped = u32::try_from(bytes).unwrap_or(u32::MAX);
            // SAFETY: pure integer FFI call.
            let rc = unsafe { sock_set_recv_buffer(handle.0, capped) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(()) }
        }

        fn set_reuse_addr(&mut self, handle: SocketHandle) -> io::Result<()> {
            // SAFETY: pure integer FFI call.
            let rc = unsafe { sock_set_reuse_addr(handle.0) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(()) }
        }

        fn join_multicast_v4(
            &mut self,
            handle: SocketHandle,
            multiaddr: Ipv4Addr,
            interface: Ipv4Addr,
        ) -> io::Result<()> {
            let group = multiaddr.octets();
            let iface = interface.octets();
            // SAFETY: both 4-byte arrays are readable for the call duration.
            let rc = unsafe { sock_join_multicast_v4(handle.0, group.as_ptr(), iface.as_ptr()) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(()) }
        }

        fn poll_many(
            &mut self,
            handles: &[(SocketHandle, u16)],
            timeout_ms: i32,
        ) -> io::Result<Vec<u16>> {
            if handles.is_empty() {
                return Ok(Vec::new());
            }
            let fds: Vec<i32> = handles.iter().map(|(h, _)| h.0).collect();
            let events: Vec<u16> = handles.iter().map(|(_, ev)| *ev).collect();
            let mut revents = vec![0u16; handles.len()];
            // SAFETY: all slices have length `handles.len()` and live for the call.
            let rc = unsafe {
                sock_poll_many(
                    fds.as_ptr(),
                    events.as_ptr(),
                    revents.as_mut_ptr(),
                    handles.len(),
                    timeout_ms,
                )
            };
            if rc < 0 {
                Err(map_errno(rc))
            } else {
                Ok(revents)
            }
        }

        fn socket_error(&mut self, handle: SocketHandle) -> io::Result<i32> {
            // SAFETY: pure integer FFI call.
            let rc = unsafe { sock_get_error(handle.0) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(rc) }
        }

        fn close(&mut self, handle: SocketHandle) -> io::Result<()> {
            // SAFETY: pure integer FFI call.
            let rc = unsafe { sock_close(handle.0) };
            if rc < 0 { Err(map_errno(rc)) } else { Ok(()) }
        }
    }

    #[derive(Default)]
    pub struct WasmMediaDecoder;

    impl TizenMediaDecoder for WasmMediaDecoder {
        fn open_video(
            &mut self,
            config: &EmssVideoConfig,
            audio: Option<&EmssAudioConfig>,
            latency: EmssLatencyMode,
        ) -> Result<TrackHandle, EmssError> {
            let (audio_channels, audio_sample_rate) = audio
                .map(|a| (a.channel_count, a.sample_rate))
                .unwrap_or((0, 0));
            // SAFETY: `config.mime_type` is valid UTF-8 for the call duration.
            let rc = unsafe {
                emss_open_video(
                    config.mime_type.as_ptr(),
                    config.mime_type.len(),
                    config.width,
                    config.height,
                    config.framerate_num,
                    config.framerate_den,
                    latency as u32,
                    audio_channels,
                    audio_sample_rate,
                )
            };
            if rc < 0 {
                Err(EmssError::from_code(rc))
            } else {
                Ok(TrackHandle(rc))
            }
        }

        fn append_video_packet(
            &mut self,
            handle: TrackHandle,
            packet: &EmssPacket<'_>,
        ) -> Result<(), EmssError> {
            // SAFETY: `packet.data` is valid for `packet.data.len()` bytes during the call.
            let rc = unsafe {
                emss_append_video_packet(
                    handle.0,
                    packet.pts_sec,
                    packet.dts_sec,
                    packet.duration_sec,
                    u32::from(packet.is_keyframe),
                    packet.width,
                    packet.height,
                    packet.framerate_num,
                    packet.framerate_den,
                    packet.session_id,
                    packet.data.as_ptr(),
                    packet.data.len(),
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(EmssError::from_code(rc))
            }
        }

        fn append_audio_packet(
            &mut self,
            pts_sec: f64,
            duration_sec: f64,
            pcm_s16le: &[u8],
        ) -> Result<(), EmssError> {
            // SAFETY: `pcm_s16le` is readable for `pcm_s16le.len()` bytes during the call.
            let rc = unsafe {
                emss_append_audio_packet(pts_sec, duration_sec, pcm_s16le.as_ptr(), pcm_s16le.len())
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(EmssError::from_code(rc))
            }
        }

        fn flush(&mut self) -> Result<(), EmssError> {
            // SAFETY: pure FFI flush call.
            let rc = unsafe { emss_flush() };
            if rc == 0 {
                Ok(())
            } else {
                Err(EmssError::from_code(rc))
            }
        }

        fn session_id(&self, handle: TrackHandle) -> i32 {
            // SAFETY: pure integer FFI query.
            unsafe { emss_video_session_id(handle.0) }
        }

        fn close(&mut self) -> Result<(), EmssError> {
            // SAFETY: pure FFI teardown call.
            let rc = unsafe { emss_close() };
            if rc == 0 {
                Ok(())
            } else {
                Err(EmssError::from_code(rc))
            }
        }
    }
}
