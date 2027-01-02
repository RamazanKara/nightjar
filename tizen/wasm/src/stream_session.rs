//! Full live GameStream session for Samsung Tizen TVs:
//! UDP video (`VideoReceiver` -> EMSS), UDP audio (`AudioReceiver` + `rusty-opus` -> EMSS PCM),
//! ENet control channel (`rusty_enet` + `ControlSession` + `InputQueue`), controller/remote/
//! keyboard/mouse input, rumble feedback, pause/resume on TV visibility change, host-gone
//! detection, and clean teardown.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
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
use rusty_enet::{Event, Host, HostSettings, MTU_MAX, Packet, PacketKind, PacketReceived, PeerID};
use serde::{Deserialize, Serialize};

use crate::audio_pipeline::{AudioPipeline, AudioPipelineStats};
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
    pub encryption_enabled: u32,
    pub cipher_choice: Option<u8>,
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
    next_video_pts_sec: f64,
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
        let audio_pipeline = AudioPipeline::new(
            audio_channels,
            cfg.audio_packet_duration_ms.unwrap_or(5),
            audio_enc,
        )?;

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

        let enet_epoch = Instant::now();
        let settings = HostSettings {
            peer_limit: 1,
            channel_limit: channel::COUNT,
            round_up_srtt: true,
            lenient_peer_address: true,
            time: Box::new(move || enet_epoch.elapsed()),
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
            next_video_pts_sec: 0.0,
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

    /// TV resumed (`visibilitychange` -> visible): reopens EMSS tracks and requests a
    /// fresh IDR keyframe over ENet so video resumes on the next frame.
    pub fn resume(&mut self) -> Result<(), String> {
        if self.state != StreamState::Paused {
            return Ok(());
        }
        let track = self
            .decoder
            .open_video(&self.video_cfg, Some(&self.audio_cfg), self.latency_mode)
            .map_err(|e| format!("EMSS reopen on resume failed: {e}"))?;
        self.video_track = Some(track);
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
                        let pts_sec = self.next_video_pts_sec;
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
                            self.next_video_pts_sec += self.frame_duration_sec;
                            self.stats.video_frames_decoded += 1;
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
                VideoEvent::Signal(VideoSignal::RequestIdr) => {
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
