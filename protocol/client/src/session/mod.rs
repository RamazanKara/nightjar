//! The streaming session: the Rust counterpart of moonlight-common-c's LiStartConnection and
//! LiStopConnection. [`Session::start`] resolves the host, runs the RTSP handshake, connects
//! the control stream and starts the video, audio and input paths on their own threads;
//! [`Session::stop`] (or dropping the session) tears them down in the C's order.
//!
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors):
//! `Connection.c`, the thread and socket parts of `VideoStream.c`, `AudioStream.c` and
//! `ControlStream.c`, with Nightjar's `android_connection.c` (input-only sessions, the
//! microphone with the last stage), its network grace and video receive buffer patches.
//! Modified 2026-12-24 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to read packet and frame counters together. On 2026-12-29, pass the optional retry
//! interval to both the video and control streams at startup.
//!
//! Applications plug in a [`VideoDecoder`], an [`AudioRenderer`] and a [`Listener`]; the
//! session never decodes, renders or plays anything itself. It is platform-neutral: the
//! Android JNI bridge and the desktop clients use the same API.

pub(crate) mod audio;
mod gauges;
mod packets;
mod types;
pub use types::*;
pub(crate) mod net;
pub(crate) mod packet_trial;
pub use packet_trial::{PacketAction, PacketPath, PacketWrite};
pub(crate) mod roam_types;
pub(crate) mod shared;
mod usb;
pub(crate) mod video;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use audio::AUDIO_QUEUE_BOUND;
pub use gauges::{AudioGauges, VideoGauges};
pub(crate) use net::route_toward;
pub use net::{is_nat64_with, is_on_link, is_private, ReceiveBuffer};
pub(crate) use net::local_address_toward;
pub use roam_types::{NetworkChange, NetworkHint, RoamingConfig};
pub(crate) use shared::Shared;
pub use video::{ChunkBatch, DECODE_UNIT_QUEUE_BOUND, VideoChunk};

use shared::HostWatch;
use crate::gamestream::session::parts::Parts;
#[cfg(test)]
use crate::gamestream::session::audio_recv;
use crate::gamestream::session::{start, video_recv};
#[cfg(test)]
use crate::gamestream::session::{ping, roam};
use start::start;

use crate::audio::AudioStats;
use crate::connect::jumbo_memory::JumboPath;
pub use rubylight_wire::launch_timeline::Timeline;
use crate::control::ControlHandle;
use crate::control::{
    ClientMessage, ConnectionStatus, ControlEvent, HdrMetadata, SendError,
};
use crate::input::InputQueue;
use crate::stream_settings::{AudioConfiguration, NegotiatedStream, OpusConfig, StreamConfig};
use crate::video::{Frame, VideoStats};

/// A running stream. Dropping it stops it.
pub struct Session {
    parts: Parts,
}

/// [`Session::input`] from any thread ([`Session::input_handle`]); input sent after the
/// session stopped is refused, as on the session itself.
#[derive(Clone)]
pub struct InputHandle(ControlHandle);

impl InputHandle {
    pub fn input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        self.0.with_input(f)
    }
}

impl Session {
    /// Connects and starts streaming; blocks until the stream runs or a stage fails. Every
    /// stage is reported to `listener` as it starts, completes or fails.
    pub fn start(
        host: &HostInfo,
        config: SessionConfig,
        video: Box<dyn VideoDecoder>,
        audio: Box<dyn AudioRenderer>,
        listener: Arc<dyn Listener>,
        interrupt: &Interrupt,
    ) -> Result<Session, StartError> {
        let jumbo_path = config.jumbo_path.clone();
        let mut parts = Parts::new(
            listener.clone(),
            config.network_priority,
            config.receive_decode_priority,
        );
        match start(
            &mut parts,
            host,
            config,
            video,
            audio,
            listener.as_ref(),
            interrupt,
        ) {
            Ok(()) => {
                parts.shared.started();
                // Only now: a start that failed says nothing about the packets.
                parts.jumbo_path = jumbo_path;
                Ok(Session { parts })
            }
            Err(mut error) => {
                // One report per attempt: the stage failure, never a termination beside it.
                if let Some(code) = parts.shared.start_failed() {
                    listener.log(&format!(
                        "The stream ended ({code}) while it started; reporting the start failure"
                    ));
                }
                listener.stage_failed(error.stage, error.code);
                error.video_abandoned = !parts.teardown();
                Err(error)
            }
        }
    }

    /// Whether the connection ended with this session's host's disconnect rather than a silence
    /// ([`ControlHandle::said_goodbye`]).
    pub fn host_said_goodbye(&self) -> bool {
        self.control_opt().is_some_and(|control| control.said_goodbye())
    }

    /// Whether the PC said that the stream failed, just back from a long silence
    /// ([`ControlHandle::gave_up`]). For the Android app, which asks the PC itself instead of in
    /// [`Listener::host_failure`].
    pub fn host_gave_up(&self) -> bool {
        self.control_opt().is_some_and(|control| control.gave_up())
    }

    /// Readies the check after the host's goodbye ([`crate::host_loss`]): `port` is the PC's HTTPS
    /// port, `gateway` this device's gateway while the PC is on its link. A connection that ends
    /// with the goodbye of a host whose server then closes (the PC shuts down, the host stops or
    /// restarts) reports [`error::HOST_GONE`]. For clients that run the check here; the Android app
    /// runs its own over both of its engines.
    pub fn watch_host(&self, port: u16, gateway: impl Fn(IpAddr) -> Option<IpAddr> + Send + Sync + 'static) {
        let (Some(remote), Some(control)) = (self.parts.remote, self.parts.control.clone()) else {
            return;
        };
        *self.parts.shared.host_watch.lock().unwrap_or_else(|p| p.into_inner()) = Some(HostWatch {
            said_goodbye: Arc::new(move || control.said_goodbye()),
            host: SocketAddr::new(remote.ip(), port),
            gateway: Arc::new(gateway),
        });
    }

    fn control_opt(&self) -> Option<&ControlHandle> {
        self.parts.control.as_ref()
    }

    /// The control stream. Invariant, not a reachable panic: a `Session` is constructed
    /// only at the end of [`Session::start`], after `start` has stored the control handle,
    /// and teardown stops it without ever clearing the field. Callers that have a
    /// no-control answer use [`Session::control_opt`] instead.
    fn control(&self) -> &ControlHandle {
        self.control_opt()
            .expect("a started session has a control stream")
    }

    /// The negotiated stream: format, encryption, host control messages and more.
    /// Invariant, not a reachable panic: `start` stores the outcome before the session is
    /// constructed and nothing ever clears it; the `&NegotiatedStream` return has no `None`
    /// form for the apps that read it right after a successful start.
    pub fn outcome(&self) -> &NegotiatedStream {
        self.parts
            .outcome
            .as_ref()
            .expect("a started session has negotiated")
    }

    /// The video socket's receive buffer as asked and as the OS granted it; None without video
    /// or when the size could not be read back.
    pub fn video_receive_buffer(&self) -> Option<ReceiveBuffer> {
        self.parts.video_receive_buffer
    }

    /// Bytes of video and audio datagrams received so far, FEC parity included: the stream's
    /// bandwidth on the wire, as Moonlight V+'s `LiGetRTPVideoBytesReceived` with audio added.
    pub fn wire_bytes(&self) -> u64 {
        self.parts.shared.wire_bytes.load(Ordering::Relaxed)
    }

    /// `LiGetPendingAudioDuration`: the milliseconds of audio queued for the renderer, counted
    /// in the stream codec's packets (32 ms AC3 frames, PCM's 1 to 5 ms packets, Opus's
    /// negotiated duration).
    pub fn pending_audio_ms(&self) -> u32 {
        self.parts.audio_shared.pending_ms()
    }

    /// The host's resolved address, or `None` if none was resolved.
    pub fn remote_address(&self) -> Option<SocketAddr> {
        self.parts.remote
    }

    /// Toggles client-to-host uplink `RLKA` Wi-Fi keep-awake datagrams on the video socket live
    /// (for Stream Doctor apply/undo parity with the host's downlink gap-fill).
    pub fn set_wifi_keepawake_uplink(&self, enabled: bool) {
        let interval = enabled.then_some(Duration::from_millis(u64::from(
            rubylight_protocol::wifi_keepawake::UPLINK_INTERVAL_MS,
        )));
        if let Some(handle) = self
            .parts
            .video
            .as_ref()
            .and_then(video_recv::VideoStream::ping_handle)
        {
            handle.set_keepawake(interval);
        }
    }

    /// Runs `f` on the input queue (`LiSend*`): keyboard, mouse, controllers, touch, pen,
    /// motion and battery events.
    pub fn input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        self.control().with_input(f)
    }

    /// The input queue for another thread, such as the one reading the mouse.
    pub fn input_handle(&self) -> InputHandle {
        InputHandle(self.control().clone())
    }

    /// `LiRequestIdrFrame`: drops pending invalidations and asks for a key frame.
    pub fn request_idr_frame(&self) {
        if let Some(control) = self.control_opt() {
            control.request_idr_frame();
        }
    }

    /// Sends a control message, such as Rubylight's 0x55xx messages (phase lock reports,
    /// display caps, reconfigure, host timing requests, cursor shape requests, controller
    /// audio).
    pub fn send(&self, message: ClientMessage) -> Result<(), SendError> {
        match self.control_opt() {
            Some(control) => control.send(message),
            None => Err(SendError::Stopped),
        }
    }

    /// Sends a clock sync probe (0x5537) stamped `client_us` and returns its sequence.
    pub fn send_clock_sync_probe(&self, client_us: u64) -> Result<u32, SendError> {
        match self.control_opt() {
            Some(control) => control.send_clock_sync_probe(client_us),
            None => Err(SendError::Stopped),
        }
    }

    /// Sends a Vibepollo / Rubylight capture-clock probe (0x5510) stamped `client_us`.
    pub fn send_capture_clock_probe(&self, client_us: u64) -> Result<(), SendError> {
        match self.control_opt() {
            Some(control) => control.send_capture_clock_probe(client_us),
            None => Err(SendError::Stopped),
        }
    }

    /// The host display's HDR state and metadata (`LiGetHdrMetadata`).
    pub fn hdr(&self) -> (bool, Option<HdrMetadata>) {
        match self.control_opt() {
            Some(control) => control.hdr(),
            None => (false, None),
        }
    }

    /// Whether a microphone stream was negotiated with encryption.
    pub fn microphone_available(&self) -> bool {
        self.parts
            .microphone
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// Sends one encoded mono Opus packet on the microphone stream.
    pub fn send_microphone(&self, opus: &[u8]) -> io::Result<()> {
        let mut guard = self
            .parts
            .microphone
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mic = guard
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "no microphone stream"))?;
        mic.send(opus)
    }

    /// The front end's word that the network changed (Android's default network callback),
    /// and what it knows about the new one. Moves the sockets and starts a roam only when the
    /// local address toward the host changed; with the same address nothing moves, and a host
    /// that went silent starts its own attempt. On a metered network without
    /// [`RoamingConfig::metered`] roaming holds off and the network grace period decides.
    /// Returns whether a roam started, else whether the stream's connection carries on: without
    /// roaming on both sides it does while the route toward the host leaves from the address
    /// the session started on, or there is no route yet.
    pub fn network_changed(&self, hint: NetworkHint) -> NetworkChange {
        let change = if let Some(roamer) = &self.parts.roamer {
            roamer.network_changed(hint)
        } else if let Some(remote) = self.parts.remote {
            self.network_changed_on(net::local_address_toward(remote))
        } else {
            NetworkChange::CarriesOn
        };
        if change == NetworkChange::CannotContinue {
            self.parts.shared.packet_route_changed();
        }
        change
    }

    /// [`Session::network_changed`] without roaming, with the route toward the host given:
    /// for tests of a route that leaves from another address than the session started on.
    #[doc(hidden)]
    pub fn network_changed_on(&self, route: io::Result<SocketAddr>) -> NetworkChange {
        match self.parts.local {
            Some(local) => NetworkChange::standing(local, route),
            None => NetworkChange::CarriesOn,
        }
    }

    /// Simulates a roam (nightjar-cli's `--roam-at`): moves the control and media sockets to
    /// new ports on `local` (the current address without one), then starts a roam. Fails
    /// without roaming on both sides.
    pub fn roam_to(&self, local: Option<IpAddr>) -> io::Result<()> {
        self.parts
            .roamer
            .as_ref()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "roaming is off for this session (the client's setting or the host)",
                )
            })?
            .roam_to(local)
    }

    /// Moves only the control socket to `local` and starts a roam, leaving the media where
    /// they are: what [`Session::roam_to`] never does, for tests of the media following on
    /// Roamed. Fails without roaming on both sides.
    #[doc(hidden)]
    pub fn roam_control_only(&self, local: IpAddr) -> io::Result<()> {
        self.parts
            .roamer
            .as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?
            .roam_control_only(local)
    }

    /// Frames waiting in the decode queue now ([`SessionStats::decode_queue_len`] without the
    /// rest of the statistics): non-zero while the decoder is behind the stream.
    pub fn decode_queue_len(&self) -> usize {
        self.parts.video_shared.as_ref().map_or(0, |video| video.queue.len())
    }

    /// The newest video frame number and its 90 kHz stream timestamp, available from
    /// the first accepted packet. Both wrap. The frame may still be incomplete or lost.
    #[cfg(any(windows, target_os = "linux"))]
    pub fn incoming_video_timestamp(&self) -> Option<(u32, u32)> {
        self.parts.video_shared.as_ref()?.incoming_video_timestamp()
    }

    /// The control connection's round-trip time and its variance, while connected.
    pub fn rtt(&self) -> Option<(Duration, Duration)> {
        self.control_opt().and_then(|control| control.round_trip_time())
    }

    /// The video figures a decoder may read while it decodes, None without video. They never
    /// take the receiver's lock, which a direct-submit decoder holds while it submits.
    pub fn video_gauges(&self) -> Option<VideoGauges> {
        self.parts.video_shared.clone().map(VideoGauges)
    }

    /// The audio figures a caller may read from any thread without taking any lock.
    pub fn audio_gauges(&self) -> AudioGauges {
        AudioGauges(self.parts.audio_shared.clone())
    }

    pub fn stats(&self) -> SessionStats {
        let control = self.control_opt();
        let mut stats = SessionStats {
            rtt: control.and_then(|control| control.round_trip_time()),
            input_contact_lost: control.is_some_and(|control| control.contact_lost()),
            connection_status: control
                .map(ControlHandle::connection_status),
            audio: *self
                .parts
                .audio_shared
                .stats
                .lock()
                .unwrap_or_else(|p| p.into_inner()),
            audio_packets: self.parts.audio_shared.packets.load(Ordering::Relaxed),
            audio_queue_len: self.parts.audio_shared.queue.len(),
            audio_queue_overflows: self
                .parts
                .audio_shared
                .queue
                .overflows
                .load(Ordering::Relaxed),
            ..Default::default()
        };
        if let Some(video) = &self.parts.video_shared {
            stats.video = video.stats();
            stats.frames_submitted = video.counters.submitted.load(Ordering::Relaxed);
            stats.frames_need_idr = video.counters.need_idr.load(Ordering::Relaxed);
            stats.decode_queue_overflows = video.counters.queue_overflows.load(Ordering::Relaxed);
            stats.early_chunks_dropped = video.counters.chunks_dropped.load(Ordering::Relaxed);
            stats.frames_skipped = video.counters.frames_skipped.load(Ordering::Relaxed);
            stats.chunks_skipped = video.counters.chunks_skipped.load(Ordering::Relaxed);
            stats.decode_queue_len = video.queue.len();
        }
        stats
    }

    /// `LiStopConnection`: stops every stream; no termination is reported afterwards.
    pub fn stop(mut self) {
        let _ = self.parts.teardown();
    }

    /// Like [`Self::stop`], returning `true` when the media threads stopped cleanly or `false` if a
    /// wedged video thread was abandoned past the teardown deadline and may still hold the
    /// decoder / GPU device. Returns only once the sound output is free for the next stream, however
    /// long that takes: call it on a thread of its own.
    pub fn stop_checked(mut self) -> bool {
        self.parts.teardown() || self.parts.outlast_audio()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.parts.teardown();
    }
}

#[cfg(test)]
mod tests;
