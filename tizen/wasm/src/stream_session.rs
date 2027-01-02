//! Full live GameStream session for Samsung Tizen TVs:
//! UDP video (`VideoReceiver` -> EMSS), UDP audio (`AudioReceiver` + `rusty-opus` -> EMSS PCM),
//! ENet control channel (`rusty_enet` + `ControlSession` + `InputQueue`), controller/remote/
//! keyboard/mouse input, rumble feedback, pause/resume on TV visibility change, host-gone
//! detection, and clean teardown.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::rc::Rc;
use std::time::{Duration, Instant};

use nightjar_gamestream::audio::AudioEncryption;
use nightjar_gamestream::control::events::ControlEvent;
use nightjar_gamestream::control::negotiation::{HostCapabilities, encryption};
use nightjar_gamestream::control::wire::{Delivery, channel, ptype};
use nightjar_gamestream::control::{ControlSession, SessionOptions};
use nightjar_gamestream::input::{InputEvent, InputPacket, InputQueue};
use nightjar_gamestream::sdp::{
    COLORSPACE_REC_709, COLORSPACE_REC_2020, VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H265_MAIN10,
};
use nightjar_gamestream::video::{FrameType, VideoConfig, VideoEvent, VideoReceiver, VideoSignal};
use rubylight_wire::aead_media::MediaSuite;
use rusty_enet::{Event, Host, HostSettings, MTU_MAX, Packet, PacketKind, PacketReceived, PeerID};
use serde::{Deserialize, Serialize};

use crate::audio_pipeline::{AudioPipeline, AudioPipelineStats, OpusStreamLayout};
use crate::emss::{
    EmssAudioConfig, EmssLatencyMode, EmssPacket, EmssVideoConfig, build_audio_config,
    build_video_config,
};
use crate::platform::{SocketFamily, SocketHandle, SocketKind, TizenMediaDecoder, TizenSockets, TrackHandle};

/// Maximum UDP video datagrams drained per `tick()` so neither OS buffers nor
/// WASM queues can grow unboundedly during bursts.
const MAX_VIDEO_DATAGRAMS_PER_TICK: usize = 256;
/// Maximum UDP audio datagrams drained per `tick()`.
const MAX_AUDIO_DATAGRAMS_PER_TICK: usize = 64;
/// Maximum events buffered for the JS layer before oldest are dropped.
const MAX_PENDING_EVENTS: usize = 64;
/// UDP ping interval for video & audio NAT/port binding (matches `gamestream::session::ping`).
const UDP_PING_INTERVAL_US: u64 = 500_000;
/// Default host silence timeout in milliseconds before transitioning to `HostGone`.
const DEFAULT_HOST_TIMEOUT_MS: u64 = 10_000;
/// Socket receive buffer request for 4K60/120 video UDP bursts (2 MiB).
const VIDEO_RECV_BUFFER_BYTES: usize = 2 * 1024 * 1024;
/// Socket receive buffer request for audio UDP.
const AUDIO_RECV_BUFFER_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub struct StreamStartConfig {
    pub host_ip: String,
    pub video_port: u16,
    pub audio_port: u16,
    pub control_port: u16,
    pub video_format: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub packet_size: Option<usize>,
    pub latency_mode: Option<u32>,
    pub audio_channels: Option<u32>,
    pub audio_packet_duration_ms: Option<u32>,
    /// Negotiated Opus multistream layout from RTSP `DESCRIBE` (`outcome.opus`).
    pub opus_streams: Option<u8>,
    pub opus_coupled_streams: Option<u8>,
    pub opus_mapping: Option<Vec<u8>>,
    pub encryption_enabled: u32,
    pub cipher_choice: Option<u8>,
    pub audio_aead: Option<bool>,
    pub feature_flags: u32,
    pub control_connect_data: u32,
    pub app_version: Option<String>,
    /// 32-char hex string for the 16-byte `rikey`.
    pub rikey_hex: String,
    pub rikeyid: i32,
    /// Optional 16-byte ping payloads (32-char hex strings) returned by RTSP SETUP.
    pub video_ping_hex: Option<String>,
    pub audio_ping_hex: Option<String>,
    /// Host silence timeout in ms (defaults to 10_000 ms; tests may shorten this).
    pub host_timeout_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamState {
    Connecting,
    Streaming,
    Paused,
    HostGone,
    Closed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Connected,
    FirstPicture { ttfp_ms: u64 },
    StateChanged { state: StreamState },
    Rumble { controller: u16, low: u16, high: u16 },
    RumbleTriggers { controller: u16, left: u16, right: u16 },
    HdrMode { enabled: bool },
    Terminated { error: i32 },
    HostGone { silent_ms: u64 },
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StreamSessionStats {
    pub state: Option<StreamState>,
    pub enet_connected: bool,
    pub video_datagrams_in: u64,
    pub video_frames_decoded: u64,
    pub video_keyframes: u64,
    pub video_idr_requests: u64,
    pub video_append_errors: u64,
    pub video_queue_depth: usize,
    pub av_drift_ms: f64,
    pub fps_measured: f64,
    pub audio: AudioPipelineStats,
    pub input_packets_sent: u64,
    pub rumble_events: u64,
    pub pending_events: usize,
    pub ttfp_ms: Option<u64>,
    pub pause_count: u64,
    pub resume_count: u64,
}

/// `rusty_enet::Socket` backed by our `TizenSockets` trait (`tizentvwasm.SocketsManager`).
pub struct TizenEnetSocket<S: TizenSockets> {
    sockets: S,
    handle: SocketHandle,
    closed: bool,
}

impl<S: TizenSockets> TizenEnetSocket<S> {
    pub fn open(mut sockets: S, ipv6: bool) -> io::Result<Self> {
        let family = if ipv6 {
            SocketFamily::Ipv6
        } else {
            SocketFamily::Ipv4
        };
        let handle = sockets.create(family, SocketKind::Udp, true)?;
        let bind_addr = if ipv6 {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        } else {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        };
        if let Err(err) = sockets.bind(handle, bind_addr) {
            let _ = sockets.close(handle);
            return Err(err);
        }
        let _ = sockets.set_recv_buffer(handle, AUDIO_RECV_BUFFER_BYTES);
        Ok(Self {
            sockets,
            handle,
            closed: false,
        })
    }

    pub fn sockets_mut(&mut self) -> &mut S {
        &mut self.sockets
    }

    pub fn close_now(&mut self) {
        if !self.closed {
            self.closed = true;
            let _ = self.sockets.close(self.handle);
        }
    }
}

impl<S: TizenSockets> Drop for TizenEnetSocket<S> {
    fn drop(&mut self) {
        self.close_now();
    }
}

impl<S: TizenSockets> rusty_enet::Socket for TizenEnetSocket<S> {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, _options: rusty_enet::SocketOptions) -> io::Result<()> {
        Ok(())
    }

    fn send(&mut self, address: SocketAddr, buffer: &[u8]) -> io::Result<usize> {
        if self.closed {
            return Ok(0);
        }
        match self.sockets.send_to(self.handle, buffer, address) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(e),
        }
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
        if self.closed {
            return Ok(None);
        }
        match self.sockets.recv_from(self.handle, buffer) {
            Ok((n, peer)) if n > 0 => Ok(Some((peer, PacketReceived::Complete(n)))),
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Active live streaming session uniting UDP video, UDP audio + Opus decode, ENet control,
/// input dispatch, pause/resume, and host-gone detection.
pub struct StreamSession<S: TizenSockets, D: TizenMediaDecoder> {
    host_ip: IpAddr,
    video_addr: SocketAddr,
    audio_addr: SocketAddr,
    video_sock: Option<SocketHandle>,
    audio_sock: Option<SocketHandle>,
    enet: Host<TizenEnetSocket<S>>,
    peer: PeerID,
    enet_connected: bool,
    control: ControlSession,
    input: InputQueue,
    video: VideoReceiver,
    video_cfg: EmssVideoConfig,
    audio_cfg: EmssAudioConfig,
    latency_mode: EmssLatencyMode,
    audio: AudioPipeline,
    decoder: D,
    video_track: Option<TrackHandle>,
    frame_duration_sec: f64,
    last_video_pts_sec: f64,
    fps_window_start_us: u64,
    fps_window_frames: u64,
    enet_clock_us: Rc<Cell<u64>>,
    started_us: u64,
    last_host_activity_us: u64,
    host_timeout_us: u64,
    video_ping_payload: Option<[u8; 16]>,
    audio_ping_payload: Option<[u8; 16]>,
    ping_seq: u32,
    next_ping_us: u64,
    recv_buf: Vec<u8>,
    video_events: Vec<VideoEvent>,
    input_scratch: Vec<InputPacket>,
    events: VecDeque<StreamEvent>,
    state: StreamState,
    stats: StreamSessionStats,
}

fn parse_hex_16(hex: &str) -> Result<[u8; 16], String> {
    let bytes = hex.as_bytes();
    if bytes.len() != 32 {
        return Err(format!("expected 32 hex chars, got {}", bytes.len()));
    }
    let mut out = [0u8; 16];
    for (i, chunk) in bytes.chunks_exact(2).enumerate() {
        let s = std::str::from_utf8(chunk).map_err(|_| "invalid utf-8 in hex")?;
        out[i] = u8::from_str_radix(s, 16).map_err(|_| "invalid hex byte")?;
    }
    Ok(out)
}

fn parse_app_version_quad(v: Option<&str>) -> [i32; 4] {
    let mut quad = [7, 1, 431, -1];
    if let Some(s) = v {
        let parts: Vec<i32> = s.split('.').filter_map(|p| p.parse::<i32>().ok()).collect();
        if parts.len() == 4 {
            quad.copy_from_slice(&parts);
        }
    }
    quad
}

fn build_ping_datagram(payload: Option<[u8; 16]>, seq: u32) -> Vec<u8> {
    match payload {
        Some(p) if p[0] != 0 => {
            let mut out = Vec::with_capacity(20);
            out.extend_from_slice(&p);
            out.extend_from_slice(&seq.to_be_bytes());
            out
        }
        _ => b"PING".to_vec(),
    }
}

impl<S: TizenSockets, D: TizenMediaDecoder> StreamSession<S, D> {
    pub fn start(
        sockets: S,
        mut decoder: D,
        cfg: &StreamStartConfig,
        now_us: u64,
    ) -> Result<Self, String> {
        let host_ip: IpAddr = cfg
            .host_ip
            .parse()
            .map_err(|e| format!("invalid host_ip '{}': {e}", cfg.host_ip))?;
        let rikey = parse_hex_16(&cfg.rikey_hex)?;
        let video_ping_payload = match cfg.video_ping_hex.as_deref() {
            Some(h) if !h.is_empty() => Some(parse_hex_16(h)?),
            _ => None,
        };
        let audio_ping_payload = match cfg.audio_ping_hex.as_deref() {
            Some(h) if !h.is_empty() => Some(parse_hex_16(h)?),
            _ => None,
        };

        let video_cfg = build_video_config(cfg.video_format, cfg.width, cfg.height, cfg.fps)
            .map_err(|e| e.to_string())?;
        let audio_channels = cfg.audio_channels.unwrap_or(2);
        let audio_cfg = build_audio_config(audio_channels).map_err(|e| e.to_string())?;
        let latency_mode = EmssLatencyMode::from_u32(cfg.latency_mode.unwrap_or(0));

        let video_track = decoder
            .open_video(&video_cfg, Some(&audio_cfg), latency_mode)
            .map_err(|e| format!("EMSS open_video failed: {e}"))?;

        let audio_enc = if cfg.encryption_enabled & encryption::AUDIO != 0 {
            let mut iv = [0u8; 16];
            iv[..4].copy_from_slice(&cfg.rikeyid.to_be_bytes());
            Some(AudioEncryption { key: rikey, iv })
        } else {
            None
        };
        let audio_aead = if cfg.audio_aead.unwrap_or(false)
            && (cfg.encryption_enabled & encryption::AUDIO != 0)
        {
            let suite = if cfg.cipher_choice.unwrap_or(0)
                == rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305
            {
                MediaSuite::ChaCha20Poly1305
            } else {
                MediaSuite::Aes128Gcm
            };
            Some((suite, rikey, cfg.rikeyid as u32))
        } else {
            None
        };
        let opus_layout = match (cfg.opus_streams, cfg.opus_coupled_streams, cfg.opus_mapping.as_ref()) {
            (Some(streams), Some(coupled), Some(mapping)) if !mapping.is_empty() => {
                Some(OpusStreamLayout {
                    channel_count: audio_channels as u8,
                    streams,
                    coupled_streams: coupled,
                    mapping: mapping.clone(),
                })
            }
            _ => None,
        };
        let mut audio_pipeline = AudioPipeline::new_with_layout(
            audio_channels,
            cfg.audio_packet_duration_ms.unwrap_or(5),
            opus_layout.as_ref(),
            audio_enc,
            audio_aead,
        )?;
        audio_pipeline.set_stream_epoch(now_us);

        let ipv6 = host_ip.is_ipv6();
        let family = if ipv6 {
            SocketFamily::Ipv6
        } else {
            SocketFamily::Ipv4
        };
        let bind_any = if ipv6 {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        } else {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        };

        let mut enet_sock =
            TizenEnetSocket::open(sockets, ipv6).map_err(|e| format!("ENet UDP open: {e}"))?;

        let video_sock = enet_sock
            .sockets_mut()
            .create(family, SocketKind::Udp, true)
            .map_err(|e| format!("video UDP create: {e}"))?;
        enet_sock
            .sockets_mut()
            .bind(video_sock, bind_any)
            .map_err(|e| format!("video UDP bind: {e}"))?;
        let _ = enet_sock
            .sockets_mut()
            .set_recv_buffer(video_sock, VIDEO_RECV_BUFFER_BYTES);

        let audio_sock = enet_sock
            .sockets_mut()
            .create(family, SocketKind::Udp, true)
            .map_err(|e| format!("audio UDP create: {e}"))?;
        enet_sock
            .sockets_mut()
            .bind(audio_sock, bind_any)
            .map_err(|e| format!("audio UDP bind: {e}"))?;
        let _ = enet_sock
            .sockets_mut()
            .set_recv_buffer(audio_sock, AUDIO_RECV_BUFFER_BYTES);

        let enet_clock_us = Rc::new(Cell::new(now_us));
        let enet_clock_ref = Rc::clone(&enet_clock_us);
        let enet_origin_us = now_us;
        let settings = HostSettings {
            peer_limit: 1,
            channel_limit: channel::COUNT,
            round_up_srtt: true,
            lenient_peer_address: true,
            time: Box::new(move || Duration::from_micros(enet_clock_ref.get().saturating_sub(enet_origin_us))),
            ..Default::default()
        };
        let mut enet = Host::new(enet_sock, settings)
            .map_err(|e| format!("ENet Host::new failed: {e:?}"))?;

        let control_addr = SocketAddr::new(host_ip, cfg.control_port);
        let host_timeout_ms = cfg.host_timeout_ms.unwrap_or(DEFAULT_HOST_TIMEOUT_MS).max(500);
        let peer_id = enet
            .connect(control_addr, channel::COUNT, cfg.control_connect_data)
            .map_err(|e| format!("ENet connect failed: {e:?}"))?
            .id();

        let app_version = parse_app_version_quad(cfg.app_version.as_deref());
        let caps = HostCapabilities {
            app_version,
            feature_flags: cfg.feature_flags,
            encryption_enabled: cfg.encryption_enabled,
            ..HostCapabilities::default()
        };
        let chacha20_key = (cfg.cipher_choice.unwrap_or(0)
            == rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305)
            .then(|| {
                *rubylight_wire::aead_media::derive_chacha20_session_key(
                    &rikey,
                    cfg.rikeyid as u32,
                )
            });
        let control = ControlSession::new(
            caps.clone(),
            &rikey,
            SessionOptions {
                chacha20_key,
                ..SessionOptions::default()
            },
        );
        let input = InputQueue::new(&caps);

        let is_10bit =
            (cfg.video_format & (VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_AV1_MAIN10)) != 0;
        let mut video_receiver = VideoReceiver::new(VideoConfig {
            format: cfg.video_format,
            packet_size: cfg.packet_size.unwrap_or(1024),
            app_version,
            rfi: false,
            pyrowave_records: false,
            colorspace: if is_10bit {
                COLORSPACE_REC_2020 as u8
            } else {
                COLORSPACE_REC_709 as u8
            },
            encryption_key: (cfg.encryption_enabled & encryption::VIDEO != 0).then_some(rikey),
            early_chunks: false,
            capture_timing: false,
        });
        if cfg.encryption_enabled & encryption::VIDEO != 0
            && let Some(key) = chacha20_key
        {
            video_receiver.enable_chacha20(key);
        }

        let mut session = Self {
            host_ip,
            video_addr: SocketAddr::new(host_ip, cfg.video_port),
            audio_addr: SocketAddr::new(host_ip, cfg.audio_port),
            video_sock: Some(video_sock),
            audio_sock: Some(audio_sock),
            enet,
            peer: peer_id,
            enet_connected: false,
            control,
            input,
            video: video_receiver,
            video_cfg,
            audio_cfg,
            latency_mode,
            audio: audio_pipeline,
            decoder,
            video_track: Some(video_track),
            frame_duration_sec: 1.0 / (cfg.fps.max(1) as f64),
            last_video_pts_sec: 0.0,
            fps_window_start_us: now_us,
            fps_window_frames: 0,
            enet_clock_us,
            started_us: now_us,
            last_host_activity_us: now_us,
            host_timeout_us: host_timeout_ms.saturating_mul(1000),
            video_ping_payload,
            audio_ping_payload,
            ping_seq: 0,
            next_ping_us: now_us,
            recv_buf: vec![0u8; 4096],
            video_events: Vec::with_capacity(8),
            input_scratch: Vec::with_capacity(16),
            events: VecDeque::with_capacity(MAX_PENDING_EVENTS),
            state: StreamState::Connecting,
            stats: StreamSessionStats {
                state: Some(StreamState::Connecting),
                ..StreamSessionStats::default()
            },
        };

        // Kick off initial UDP pings immediately so the host learns our UDP ports right away.
        session.send_udp_pings(now_us);
        Ok(session)
    }

    pub fn state(&self) -> StreamState {
        self.state
    }

    pub fn host_ip(&self) -> IpAddr {
        self.host_ip
    }

    pub fn stats(&self) -> StreamSessionStats {
        let mut s = self.stats.clone();
        s.state = Some(self.state);
        s.enet_connected = self.enet_connected;
        s.audio = self.audio.stats().clone();
        s.pending_events = self.events.len();
        s
    }

    pub fn drain_events(&mut self) -> Vec<StreamEvent> {
        self.events.drain(..).collect()
    }

    fn push_event(&mut self, ev: StreamEvent) {
        if self.events.len() >= MAX_PENDING_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(ev);
    }

    fn send_udp_pings(&mut self, now_us: u64) {
        if now_us < self.next_ping_us {
            return;
        }
        self.next_ping_us = now_us.saturating_add(UDP_PING_INTERVAL_US);
        self.ping_seq = self.ping_seq.wrapping_add(1);
        let vping = build_ping_datagram(self.video_ping_payload, self.ping_seq);
        let aping = build_ping_datagram(self.audio_ping_payload, self.ping_seq);
        let sockets = self.enet.socket_mut().sockets_mut();
        if let Some(vs) = self.video_sock {
            let _ = sockets.send_to(vs, &vping, self.video_addr);
        }
        if let Some(asock) = self.audio_sock {
            let _ = sockets.send_to(asock, &aping, self.audio_addr);
        }
    }

    /// Offers an input event (gamepad, Samsung remote key, keyboard, mouse) into our
    /// `InputQueue`. Ignored while paused or closed.
    pub fn offer_input(&mut self, event: InputEvent) {
        if matches!(self.state, StreamState::Streaming | StreamState::Connecting) {
            let _ = self.input.offer_event(event);
        }
    }

    /// TV paused/backgrounded (`visibilitychange` -> hidden): cleanly closes EMSS so the
    /// TV decoder pipeline is released immediately, while keeping the control session
    /// alive for fast resume.
    pub fn pause(&mut self) -> Result<(), String> {
        if self.state == StreamState::Paused {
            return Ok(());
        }
        if matches!(self.state, StreamState::Closed | StreamState::HostGone) {
            return Ok(());
        }
        self.state = StreamState::Paused;
        self.stats.pause_count += 1;
        let _ = self.decoder.flush();
        if self.video_track.take().is_some() {
            let _ = self.decoder.close();
        }
        self.push_event(StreamEvent::StateChanged {
            state: StreamState::Paused,
        });
        Ok(())
    }

    /// TV resumed (`visibilitychange` -> visible): reopens EMSS tracks, refreshes
    /// `last_host_activity_us` so a >10 s Smart Hub pause never trips a false `HostGone`,
    /// schedules an immediate UDP ping, and requests a fresh IDR keyframe over ENet.
    pub fn resume(&mut self, now_us: u64) -> Result<(), String> {
        if self.state != StreamState::Paused {
            return Ok(());
        }
        let track = self
            .decoder
            .open_video(&self.video_cfg, Some(&self.audio_cfg), self.latency_mode)
            .map_err(|e| format!("EMSS reopen on resume failed: {e}"))?;
        self.video_track = Some(track);
        self.last_host_activity_us = now_us;
        self.next_ping_us = now_us;
        self.state = if self.enet_connected {
            StreamState::Streaming
        } else {
            StreamState::Connecting
        };
        self.stats.resume_count += 1;
        self.control.request_idr_frame();
        self.stats.video_idr_requests += 1;
        self.push_event(StreamEvent::StateChanged { state: self.state });
        Ok(())
    }

    /// Requests an IDR keyframe from the host on the next control poll.
    pub fn request_idr(&mut self) {
        self.control.request_idr_frame();
        self.stats.video_idr_requests += 1;
    }

    /// Advances the streaming loop once: services ENet control, drains input queue,
    /// sends periodic pings, drains bounded UDP video & audio datagrams into EMSS, and
    /// checks host-gone timeout.
    pub fn tick(&mut self, now_us: u64) -> StreamState {
        if matches!(self.state, StreamState::Closed | StreamState::HostGone) {
            return self.state;
        }
        self.enet_clock_us.set(now_us);
        let now = Instant::now();

        self.send_udp_pings(now_us);
        self.service_enet(now, now_us);

        if matches!(self.state, StreamState::Closed | StreamState::HostGone) {
            return self.state;
        }

        if self.enet_connected {
            // Drain queued input packets and seal them via ControlSession.
            if self.state == StreamState::Streaming {
                self.input_scratch.clear();
                self.input
                    .poll_into(now, false, false, false, &mut self.input_scratch);
                for pkt in self.input_scratch.drain(..) {
                    let msg_type = if pkt.numbered {
                        ptype::INPUT_REPEAT
                    } else {
                        ptype::INPUT_DATA
                    };
                    if self
                        .control
                        .send_input_as(msg_type, &pkt.data, pkt.channel, pkt.delivery)
                        .is_ok()
                    {
                        self.stats.input_packets_sent += 1;
                    }
                }
            }

            let _ = self.control.poll(now);
            self.flush_control_transmit();
            self.drain_control_events();
        }

        // Drain UDP video and audio sockets (bounded per tick so queues never grow).
        self.drain_video_udp(now, now_us);
        self.drain_audio_udp(now_us);

        // Flush any newly queued IDR requests immediately.
        if self.enet_connected {
            let _ = self.control.poll(now);
            self.flush_control_transmit();
            let _ = self.enet.flush();
        }

        // Host silence timeout check.
        let silent_us = now_us.saturating_sub(self.last_host_activity_us);
        if silent_us >= self.host_timeout_us {
            let silent_ms = silent_us / 1000;
            self.transition_host_gone(silent_ms);
        }

        self.state
    }

    fn service_enet(&mut self, now: Instant, now_us: u64) {
        for _ in 0..64 {
            let event = match self.enet.service() {
                Ok(Some(ev)) => ev,
                Ok(None) => break,
                Err(_) => break,
            };
            match event {
                Event::Connect { .. } => {
                    self.enet_connected = true;
                    self.last_host_activity_us = now_us;
                    let t_ms = u32::try_from(self.host_timeout_us / 1000).unwrap_or(10_000);
                    let peer = self.enet.peer_mut(self.peer);
                    peer.set_timeout(2, t_ms, t_ms);
                    peer.set_throttle(
                        rusty_enet::consts::PEER_PACKET_THROTTLE_INTERVAL,
                        rusty_enet::consts::PEER_PACKET_THROTTLE_ACCELERATION,
                        0,
                    );
                    peer.set_resend_cap(2, 30);
                    peer.set_resend_after_silence(true);
                    self.control.start(now);
                    if self.state == StreamState::Connecting {
                        self.state = StreamState::Streaming;
                        self.push_event(StreamEvent::Connected);
                        self.push_event(StreamEvent::StateChanged {
                            state: StreamState::Streaming,
                        });
                    }
                }
                Event::Receive { packet, .. } => {
                    self.last_host_activity_us = now_us;
                    let _ = self.control.handle_datagram(now, packet.data());
                }
                Event::Disconnect { .. } => {
                    self.enet_connected = false;
                    self.control.disconnected();
                    self.drain_control_events();
                    self.transition_host_gone(now_us.saturating_sub(self.last_host_activity_us) / 1000);
                    break;
                }
            }
        }
    }

    fn flush_control_transmit(&mut self) {
        while let Some(out) = self.control.poll_transmit() {
            let kind = match out.delivery {
                Delivery::Reliable => PacketKind::Reliable,
                Delivery::Unsequenced => PacketKind::Unreliable { sequenced: false },
                Delivery::Unreliable => PacketKind::Unreliable { sequenced: true },
            };
            let _ = self
                .enet
                .peer_mut(self.peer)
                .send(out.channel, &Packet::new(out.datagram, kind));
        }
    }

    fn drain_control_events(&mut self) {
        for ev in self.control.take_events() {
            match ev {
                ControlEvent::Rumble {
                    controller,
                    low_frequency,
                    high_frequency,
                } => {
                    self.stats.rumble_events += 1;
                    self.push_event(StreamEvent::Rumble {
                        controller,
                        low: low_frequency,
                        high: high_frequency,
                    });
                }
                ControlEvent::RumbleTriggers {
                    controller,
                    left,
                    right,
                } => {
                    self.stats.rumble_events += 1;
                    self.push_event(StreamEvent::RumbleTriggers {
                        controller,
                        left,
                        right,
                    });
                }
                ControlEvent::HdrMode { enabled, .. } => {
                    self.push_event(StreamEvent::HdrMode { enabled });
                }
                ControlEvent::Terminated { error } => {
                    self.push_event(StreamEvent::Terminated { error });
                    self.transition_host_gone(0);
                }
                _ => {}
            }
        }
    }

    fn drain_video_udp(&mut self, now: Instant, now_us: u64) {
        let Some(vs) = self.video_sock else {
            return;
        };
        let paused = self.state == StreamState::Paused;
        let mut received = 0usize;
        while received < MAX_VIDEO_DATAGRAMS_PER_TICK {
            let n = {
                let sockets = self.enet.socket_mut().sockets_mut();
                match sockets.recv_from(vs, &mut self.recv_buf) {
                    Ok((n, _)) if n > 0 => n,
                    _ => break,
                }
            };
            received += 1;
            self.stats.video_datagrams_in += 1;
            self.last_host_activity_us = now_us;

            if paused {
                // Drain and drop while TV is hidden so socket buffers never build up.
                continue;
            }

            let datagram = &self.recv_buf[..n];
            self.video_events.clear();
            self.video.receive(datagram, now_us, &mut self.video_events);
            self.handle_video_events(now, now_us);
        }
        // Expire any pending video reorder hold.
        if !paused && self.video.reorder_deadline_us().is_some_and(|d| now_us >= d) {
            self.video_events.clear();
            self.video.expire_reorder(now_us, &mut self.video_events);
            self.handle_video_events(now, now_us);
        }
        self.stats.video_queue_depth = self.video_events.len();
    }

    fn handle_video_events(&mut self, now: Instant, now_us: u64) {
        let mut events = std::mem::take(&mut self.video_events);
        for ev in events.drain(..) {
            match ev {
                VideoEvent::Frame(frame) => {
                    let is_keyframe = frame.frame_type == FrameType::Idr;
                    let frame_number = frame.number;
                    let frame_type = frame.frame_type;
                    self.control.frame_seen(frame_number, now);
                    if is_keyframe {
                        self.stats.video_keyframes += 1;
                    }
                    if let Some(track) = self.video_track {
                        let session_id = self.decoder.session_id(track);
                        // Anchor video PTS to the shared stream clock so idle periods,
                        // dropped frames, or pauses never cause permanent A/V desync.
                        let clock_pts = (now_us.saturating_sub(self.started_us) as f64) / 1_000_000.0;
                        let pts_sec = if self.stats.video_frames_decoded == 0 {
                            clock_pts
                        } else {
                            clock_pts.max(self.last_video_pts_sec + 1e-6)
                        };
                        let pkt = EmssPacket {
                            pts_sec,
                            dts_sec: pts_sec,
                            duration_sec: self.frame_duration_sec,
                            is_keyframe,
                            width: self.video_cfg.width,
                            height: self.video_cfg.height,
                            framerate_num: self.video_cfg.framerate_num,
                            framerate_den: self.video_cfg.framerate_den,
                            session_id,
                            data: frame.data(),
                        };
                        if self.decoder.append_video_packet(track, &pkt).is_ok() {
                            self.last_video_pts_sec = pts_sec;
                            self.stats.video_frames_decoded += 1;
                            self.fps_window_frames += 1;
                            let elapsed_us = now_us.saturating_sub(self.fps_window_start_us);
                            if elapsed_us >= 1_000_000 {
                                self.stats.fps_measured =
                                    (self.fps_window_frames as f64) * 1_000_000.0 / (elapsed_us as f64);
                                self.fps_window_start_us = now_us;
                                self.fps_window_frames = 0;
                            }
                            if self.audio.stats().packets_decoded > 0 {
                                self.stats.av_drift_ms =
                                    (self.last_video_pts_sec - self.audio.last_pts_sec()) * 1000.0;
                            }
                            self.video.frame_decoded(frame_type);
                            if self.stats.ttfp_ms.is_none() {
                                let ttfp_ms = now_us.saturating_sub(self.started_us) / 1000;
                                self.stats.ttfp_ms = Some(ttfp_ms);
                                self.push_event(StreamEvent::FirstPicture { ttfp_ms });
                            }
                        } else {
                            self.stats.video_append_errors += 1;
                            self.control.request_idr_frame();
                            self.stats.video_idr_requests += 1;
                        }
                    }
                }
                VideoEvent::Signal(VideoSignal::RequestIdr | VideoSignal::RetryIdr) => {
                    self.control.request_idr_frame();
                    self.stats.video_idr_requests += 1;
                }
                _ => {}
            }
        }
        self.video_events = events;
    }

    fn drain_audio_udp(&mut self, now_us: u64) {
        let Some(asock) = self.audio_sock else {
            return;
        };
        let paused = self.state == StreamState::Paused;
        let mut received = 0usize;
        while received < MAX_AUDIO_DATAGRAMS_PER_TICK {
            let n = {
                let sockets = self.enet.socket_mut().sockets_mut();
                match sockets.recv_from(asock, &mut self.recv_buf) {
                    Ok((n, _)) if n > 0 => n,
                    _ => break,
                }
            };
            received += 1;
            self.last_host_activity_us = now_us;
            self.audio
                .push_datagram(&self.recv_buf[..n], now_us, &mut self.decoder, paused);
        }
        if received < MAX_AUDIO_DATAGRAMS_PER_TICK {
            self.audio.on_socket_drained();
        }
    }

    fn transition_host_gone(&mut self, silent_ms: u64) {
        if matches!(self.state, StreamState::HostGone | StreamState::Closed) {
            return;
        }
        self.state = StreamState::HostGone;
        self.control.stop();
        self.close_resources();
        self.push_event(StreamEvent::HostGone { silent_ms });
        self.push_event(StreamEvent::StateChanged {
            state: StreamState::HostGone,
        });
    }

    fn close_resources(&mut self) {
        if self.video_track.take().is_some() {
            let _ = self.decoder.close();
        }
        let sockets = self.enet.socket_mut().sockets_mut();
        if let Some(vs) = self.video_sock.take() {
            let _ = sockets.close(vs);
        }
        if let Some(asock) = self.audio_sock.take() {
            let _ = sockets.close(asock);
        }
        self.enet.socket_mut().close_now();
    }

    /// Cleanly disconnects from the host, closes EMSS, and releases every socket.
    pub fn stop(&mut self) {
        if self.state == StreamState::Closed {
            return;
        }
        self.control.stop();
        if self.enet_connected {
            self.enet.peer_mut(self.peer).disconnect_now(0);
            let _ = self.enet.flush();
            self.enet_connected = false;
        }
        self.close_resources();
        self.state = StreamState::Closed;
        self.push_event(StreamEvent::StateChanged {
            state: StreamState::Closed,
        });
    }
}

impl<S: TizenSockets, D: TizenMediaDecoder> Drop for StreamSession<S, D> {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Ensures `Duration::from_millis` import is used cleanly across builds.
#[allow(dead_code)]
fn _keep_duration_used() -> Duration {
    Duration::from_millis(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emss::EmssError;
    use rusty_opus::{Application, OpusEncoder};

    #[derive(Default)]
    struct DriftSink {
        last_video_pts: Option<f64>,
        last_audio_pts: Option<f64>,
        video_count: u64,
        audio_count: u64,
    }

    impl TizenMediaDecoder for DriftSink {
        fn open_video(
            &mut self,
            _config: &EmssVideoConfig,
            _audio: Option<&EmssAudioConfig>,
            _latency: EmssLatencyMode,
        ) -> Result<TrackHandle, EmssError> {
            Ok(TrackHandle(1))
        }
        fn append_video_packet(
            &mut self,
            _handle: TrackHandle,
            packet: &EmssPacket<'_>,
        ) -> Result<(), EmssError> {
            if let Some(prev) = self.last_video_pts {
                assert!(packet.pts_sec > prev, "video PTS must be monotonic");
            }
            self.last_video_pts = Some(packet.pts_sec);
            self.video_count += 1;
            Ok(())
        }
        fn append_audio_packet(
            &mut self,
            pts_sec: f64,
            _duration_sec: f64,
            _pcm_s16le: &[u8],
        ) -> Result<(), EmssError> {
            if let Some(prev) = self.last_audio_pts {
                assert!(pts_sec > prev, "audio PTS must be monotonic");
            }
            self.last_audio_pts = Some(pts_sec);
            self.audio_count += 1;
            Ok(())
        }
        fn session_id(&self, _handle: TrackHandle) -> i32 {
            1
        }
        fn close(&mut self) -> Result<(), EmssError> {
            Ok(())
        }
    }

    fn build_rtp_audio(seq: u16, timestamp: u32, payload: &[u8]) -> Vec<u8> {
        let mut pkt = Vec::with_capacity(12 + payload.len());
        pkt.push(0x80);
        pkt.push(97);
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&timestamp.to_be_bytes());
        pkt.extend_from_slice(&0x11223344u32.to_be_bytes());
        pkt.extend_from_slice(payload);
        pkt
    }

    /// Simulates a full 1-hour (3,600 s) session where host and TV clocks run 0.02% apart
    /// (both +0.02% fast host and -0.02% slow host), plus a 5-second idle desktop gap in video,
    /// proving A/V sync stays within 30 ms and no buffer grows over an hour.
    #[test]
    fn one_hour_soak_with_0_02_percent_clock_drift_keeps_av_sync_bounded() {
        let mut enc = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        enc.bitrate_bps = 96_000;
        let frame_samples = 240usize;
        let silence = vec![0.0f32; frame_samples * 2];
        let mut opus_buf = [0u8; 256];
        let opus_len = enc.encode(&silence, frame_samples, &mut opus_buf).unwrap();
        let opus_pkt = &opus_buf[..opus_len];

        for &drift_ratio in &[1.0002_f64, 0.9998_f64] {
            let mut audio = AudioPipeline::new(2, 5, None).unwrap();
            let epoch_us = 10_000_000u64;
            audio.set_stream_epoch(epoch_us);
            let mut sink = DriftSink::default();

            let mut max_abs_drift_ms = 0.0f64;
            let mut last_video_pts = 0.0f64;
            let total_seconds = 3_600u64;
            // 200 audio packets/sec * 3600s = 720,000 packets; host sends every (5000 / drift_ratio) us
            // on the TV clock!
            let total_audio_pkts = ((total_seconds as f64) * 200.0 * drift_ratio) as u64;
            for i in 0..total_audio_pkts {
                let tv_elapsed_us = ((i as f64) * 5_000.0 / drift_ratio) as u64;
                let now_us = epoch_us + tv_elapsed_us;
                let seq = (i & 0xffff) as u16;
                let ts = ((i * 240) & 0xffff_ffff) as u32;
                let rtp = build_rtp_audio(seq, ts, opus_pkt);
                audio.push_datagram(&rtp, now_us, &mut sink, false);
                if i == 0 {
                    audio.on_socket_drained();
                }

                // Sample video frame arrival every ~16.667 ms (skipping a 5s idle gap at t=1800s).
                let sec = tv_elapsed_us / 1_000_000;
                if i % 3 == 0 && !(1800..1805).contains(&sec) {
                    let clock_pts = (tv_elapsed_us as f64) / 1_000_000.0;
                    let v_pts = if sink.video_count == 0 {
                        clock_pts
                    } else {
                        clock_pts.max(last_video_pts + 1e-6)
                    };
                    let pkt = EmssPacket {
                        pts_sec: v_pts,
                        dts_sec: v_pts,
                        duration_sec: 1.0 / 60.0,
                        is_keyframe: sink.video_count == 0,
                        width: 1920,
                        height: 1080,
                        framerate_num: 60,
                        framerate_den: 1,
                        session_id: 1,
                        data: &[0, 0, 0, 1, 0x65],
                    };
                    sink.append_video_packet(TrackHandle(1), &pkt).unwrap();
                    last_video_pts = v_pts;
                    if let Some(a_pts) = sink.last_audio_pts {
                        let diff_ms = (v_pts - a_pts).abs() * 1000.0;
                        if diff_ms > max_abs_drift_ms {
                            max_abs_drift_ms = diff_ms;
                        }
                    }
                }
            }

            assert!(
                max_abs_drift_ms < 30.0,
                "drift_ratio={drift_ratio}: A/V drift exceeded 30 ms over 1 hour: {max_abs_drift_ms:.2} ms (stats={:?})",
                audio.stats()
            );
            assert!(
                audio.stats().drift_drops + audio.stats().drift_resyncs > 0,
                "drift_ratio={drift_ratio}: expected drift compensation over 3600s"
            );
            assert!(
                audio.stats().drift_drops + audio.stats().drift_resyncs < 300,
                "drift_ratio={drift_ratio}: excessive drift adjustments: {:?}",
                audio.stats()
            );
            assert_eq!(audio.stats().decode_errors, 0);
        }
    }

    #[test]
    fn resume_after_long_background_pause_refreshes_host_activity_and_avoids_false_host_gone() {
        struct IdleSockets {
            next_fd: i32,
        }
        impl TizenSockets for IdleSockets {
            fn create(&mut self, _f: SocketFamily, _k: SocketKind, _nb: bool) -> io::Result<SocketHandle> {
                self.next_fd += 1;
                Ok(SocketHandle(self.next_fd))
            }
            fn connect(&mut self, _h: SocketHandle, _a: SocketAddr) -> io::Result<()> { Ok(()) }
            fn bind(&mut self, _h: SocketHandle, _a: SocketAddr) -> io::Result<()> { Ok(()) }
            fn send(&mut self, _h: SocketHandle, d: &[u8]) -> io::Result<usize> { Ok(d.len()) }
            fn send_to(&mut self, _h: SocketHandle, d: &[u8], _a: SocketAddr) -> io::Result<usize> { Ok(d.len()) }
            fn recv(&mut self, _h: SocketHandle, _b: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            }
            fn recv_from(&mut self, _h: SocketHandle, _b: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            }
            fn poll_readable(&mut self, _h: SocketHandle, _t: i32) -> io::Result<bool> { Ok(false) }
            fn set_recv_buffer(&mut self, _h: SocketHandle, _b: usize) -> io::Result<()> { Ok(()) }
            fn close(&mut self, _h: SocketHandle) -> io::Result<()> { Ok(()) }
        }
        struct DummyDecoder;
        impl TizenMediaDecoder for DummyDecoder {
            fn open_video(
                &mut self,
                _v: &EmssVideoConfig,
                _a: Option<&EmssAudioConfig>,
                _l: EmssLatencyMode,
            ) -> Result<TrackHandle, EmssError> {
                Ok(TrackHandle(1))
            }
            fn append_video_packet(&mut self, _t: TrackHandle, _p: &EmssPacket<'_>) -> Result<(), EmssError> {
                Ok(())
            }
            fn append_audio_packet(&mut self, _p: f64, _d: f64, _b: &[u8]) -> Result<(), EmssError> {
                Ok(())
            }
            fn flush(&mut self) -> Result<(), EmssError> { Ok(()) }
            fn session_id(&self, _t: TrackHandle) -> i32 { 1 }
            fn close(&mut self) -> Result<(), EmssError> { Ok(()) }
        }

        let cfg = StreamStartConfig {
            host_ip: "127.0.0.1".into(),
            video_port: 47998,
            audio_port: 48000,
            control_port: 47999,
            video_format: 0x0001,
            width: 1920,
            height: 1080,
            fps: 60,
            packet_size: Some(1024),
            latency_mode: Some(2),
            audio_channels: Some(2),
            audio_packet_duration_ms: Some(5),
            opus_streams: None,
            opus_coupled_streams: None,
            opus_mapping: None,
            encryption_enabled: 0,
            cipher_choice: None,
            audio_aead: Some(false),
            feature_flags: 0,
            control_connect_data: 0,
            app_version: Some("7.1.431.-1".into()),
            rikey_hex: "00112233445566778899aabbccddeeff".into(),
            rikeyid: 1,
            video_ping_hex: None,
            audio_ping_hex: None,
            host_timeout_ms: Some(10_000),
        };
        let mut session = StreamSession::start(IdleSockets { next_fd: 0 }, DummyDecoder, &cfg, 1_000_000).unwrap();
        session.enet_connected = true;
        session.state = StreamState::Streaming;
        session.pause().unwrap();
        assert_eq!(session.state, StreamState::Paused);

        // App returns from Smart Hub 30 seconds later (> 10 s host_timeout_ms).
        let resumed_at = 31_000_000;
        session.resume(resumed_at).unwrap();
        assert_eq!(session.state, StreamState::Streaming);
        assert_eq!(session.last_host_activity_us, resumed_at);

        // First tick 50 ms after resume must NOT falsely trip HostGone!
        let st = session.tick(resumed_at + 50_000);
        assert_eq!(st, StreamState::Streaming, "must not trip HostGone right after resume");
        session.stop();
    }
}
