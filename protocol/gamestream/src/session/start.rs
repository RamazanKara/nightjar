//! Internal to the sibling Nightjar crates.
//! Session startup sequence: name resolution, RTSP handshake, and control, video, audio and
//! input stream startup.
//!
//! Ported from moonlight-common-c's `Connection.c` (GPL-3.0, Cameron Gutman and contributors)
//! and Nightjar's `android_connection.c`.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use aes::cipher::KeyInit;
use rubylight_traverse::tunnel::{self, local_end};

use super::parts::Parts;
use super::{Microphone, audio_recv, ping, roam, video_recv as video};
use crate::audio::{AudioConfig, AudioEncryption, AudioReceiver};
use crate::control::driver::{self, DriverConfig};
use crate::control::{ClientMessage, ControlEvent, HostCapabilities, SessionOptions};
use crate::input::microphone;
use crate::priority::Qos;
use crate::roaming::RoamEvent;
use crate::rtsp::{self, Handshake, HandshakeParams, RtspError};
use crate::sdp::{self, StreamConfig, StreamLocation};
use crate::session::shared::io_code;
use crate::session::{
    AudioRenderer, AudioSetup, DECODE_UNIT_QUEUE_BOUND, HostInfo, Interrupt, Listener, Location,
    SessionConfig, Stage, StartError, VideoDecoder, VideoSetup, error, net,
};
use crate::stream_settings::NegotiatedStream;
use crate::video::{VideoConfig, VideoReceiver};

/// Receive buffer asked for on the audio UDP socket (`256 KiB` covers hundreds of milliseconds of
/// uncompressed PCM or multi-second Opus bursts against OS scheduling jitter).
const AUDIO_RECV_BUFFER: usize = 256 * 1024;

/// The local/remote decision and the packet size cap for `Auto`.
pub fn decide_location(location: Location, remote: IpAddr, stream: &mut StreamConfig) {
    stream.location = match location {
        Location::Local => StreamLocation::Local,
        Location::Remote => StreamLocation::Remote,
        Location::Auto => {
            let nat64 = net::is_nat64(remote);
            // Private, or an IPv6 global address on this device's own link
            // (a dual-stack LAN): both are local, neither gets the remote
            // packet cap. A NAT64 address is remote whatever shares its /64.
            if !nat64 && (net::is_private(remote) || net::is_on_link(remote)) {
                StreamLocation::Local
            } else {
                stream.packet_size = if remote.is_ipv4() || nat64 {
                    1024
                } else {
                    1184
                };
                StreamLocation::Remote
            }
        }
    };
}

/// Whether the session sends microphone audio to the host's `mic_port` (0: none offered).
/// `Err` says why not: a remote monitor is view-only and sends nothing from this client, and
/// without negotiated encryption the voice would go out in the clear.
pub fn microphone_wanted(
    mic_port: u16,
    encryption_enabled: u32,
    remote_monitor: bool,
) -> Result<bool, &'static str> {
    if mic_port == 0 {
        Ok(false)
    } else if remote_monitor {
        Err("Microphone: off in a remote monitor session")
    } else if encryption_enabled & sdp::SS_ENC_MICROPHONE == 0 {
        Err("Microphone: encryption was not negotiated; not sending")
    } else {
        Ok(true)
    }
}

/// Sends an immediate audio ping once RTSP PLAY has succeeded so hosts that activate the
/// session on PLAY register the audio UDP peer right away instead of waiting out the 500 ms
/// ping interval when the pre-PLAY ping (sent for GFE 3.22) was dropped.
pub fn ping_audio_after_play(audio_pinger: Option<&ping::Pinger>) {
    if let Some(pinger) = audio_pinger {
        pinger.handle().ping_now();
    }
}

/// The microphone's socket; a failure costs only the microphone, and the listener hears why.
pub fn open_microphone_socket(
    local: SocketAddr,
    location: StreamLocation,
    network_priority: bool,
    listener: &dyn Listener,
) -> Option<UdpSocket> {
    match net::bind_udp(local, 0, Qos::Audio, location, network_priority, |m| {
        listener.warn(m)
    }) {
        Ok(socket) => Some(socket),
        Err(e) => {
            listener.warn(&format!("Microphone: could not open the socket: {e}"));
            None
        }
    }
}

pub fn start(
    parts: &mut Parts,
    host: &HostInfo,
    mut config: SessionConfig,
    video_decoder: Box<dyn VideoDecoder>,
    audio_renderer: Box<dyn AudioRenderer>,
    listener: &dyn Listener,
    interrupt: &Interrupt,
) -> Result<(), StartError> {
    let fail = |stage: Stage, code: i32, message: String| StartError {
        stage,
        code,
        message,
        video_abandoned: false,
    };
    let check_interrupt = |stage: Stage| {
        if interrupt.is_interrupted() {
            Err(fail(stage, error::FAILED, "interrupted".into()))
        } else {
            Ok(())
        }
    };
    let no_input = config.remote_monitor || config.speakers_only;
    if config.speakers_only {
        config.input_only = true;
    }
    if host.server_codec_mode_support == 0 {
        return Err(fail(
            Stage::PlatformInit,
            error::FAILED,
            "server_codec_mode_support must be set".into(),
        ));
    }

    listener.stage_starting(Stage::PlatformInit);
    listener.stage_complete(Stage::PlatformInit);

    listener.stage_starting(Stage::NameResolution);
    let rtsp_port = rtsp::rtsp_port_from_session_url(host.rtsp_session_url.as_deref());
    // The well-known HTTP ports always listen on a standard host; 48010 may not yet.
    let test_ports: &[u16] = if rtsp_port != rtsp::DEFAULT_RTSP_PORT {
        &[rtsp_port]
    } else {
        &[47984, 47989, 48010]
    };
    // The addresses are probed at once (`net::probe`), and a second time a second later when none
    // answers: the network may have dropped the first round, or the host may not listen on an
    // alternate RTSP port yet.
    let timeline = config.timeline.clone();
    let began = Instant::now();
    let remote = net::resolve_in_two_rounds(
        rtsp_port != rtsp::DEFAULT_RTSP_PORT,
        || net::resolve(&host.address, test_ports),
        || {
            let until = Instant::now() + Duration::from_secs(1);
            loop {
                if interrupt.is_interrupted() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "interrupted",
                    ));
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(());
                }
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
        },
    )
    .map_err(|e| fail(Stage::NameResolution, io_code(&e), e.to_string()))?;
    check_interrupt(Stage::NameResolution)?;
    let local = net::local_address_toward(net::with_port(remote, rtsp_port))
        .map_err(|e| fail(Stage::NameResolution, io_code(&e), e.to_string()))?;
    timeline.took("address", began, began.elapsed());
    parts.remote = Some(remote);
    parts.local = Some(local);
    listener.stage_complete(Stage::NameResolution);
    decide_location(config.location, remote.ip(), &mut config.stream);
    if !config.input_only
        && config.stream.location == StreamLocation::Local
        && config.stream.supported_video_formats & sdp::VIDEO_FORMAT_MASK_PYROWAVE == 0
        && let Some(path) = config.packet_path.take()
    {
        *parts.shared.packet_trial.lock().unwrap() =
            crate::session::packet_trial::Trial::start(path, &mut config.stream.packet_size);
    }
    if !config.input_only && config.stream.recv_buf_kib == 0 {
        let asked = crate::video::recv_buffer_size(
            config.stream.bitrate_kbps.max(0) as u32,
            config.stream.packet_size.max(0) as usize,
        );
        if let Some(buffer) = net::probe_udp_recv_buffer(local, asked) {
            config.stream.recv_buf_kib = buffer.granted_kib();
        }
    }

    listener.stage_starting(Stage::AudioStreamInit);
    listener.stage_complete(Stage::AudioStreamInit);

    listener.stage_starting(Stage::RtspHandshake);
    let rtsp_fail = |e: RtspError| fail(Stage::RtspHandshake, rtsp_error_code(&e), e.to_string());
    let mut handshake = Handshake::new(HandshakeParams {
        address: remote.ip(),
        app_version: host.app_version.clone(),
        server_codec_mode_support: host.server_codec_mode_support,
        rtsp_session_url: host.rtsp_session_url.clone(),
        config: config.stream.clone(),
    })
    .map_err(rtsp_fail)?;
    let mut rtsp_address = remote;
    rtsp_address.set_port(handshake.rtsp_port());
    let here = local_end(rtsp_address, tunnel::Protocol::Tcp).port();
    if here != rtsp_address.port() {
        listener.log(&format!(
            "The PC's ports have other numbers on this device, where another program holds them: \
             {here} for its RTSP port {}",
            rtsp_address.port()
        ));
    }
    let interrupted = interrupt.flag.clone();
    let mut connections = rtsp::Connections::new(rtsp_address);
    loop {
        let requests = handshake.next_requests().map_err(rtsp_fail)?;
        if requests.is_empty() {
            break;
        }
        let responses = timeline
            .step("rtsp", || {
                connections.round(
                    &requests,
                    handshake.prepare_next(),
                    &interrupted,
                    config.network_priority,
                    |m| listener.warn(m),
                )
            })
            .map_err(rtsp_fail)?;
        handshake.handle_responses(&responses).map_err(rtsp_fail)?;
        if parts.audio_socket.is_none()
            && let Some(port) = handshake.audio_port()
        {
            // notifyAudioPortNegotiationComplete: ping before PLAY.
            let audio_target = net::media_target(remote, port);
            let socket = net::bind_udp(
                local,
                AUDIO_RECV_BUFFER,
                Qos::Audio,
                config.stream.location,
                config.network_priority,
                |m| listener.warn(m),
            )
            .and_then(|socket| {
                socket.connect(audio_target)?;
                Ok(socket)
            })
            .map_err(|e| fail(Stage::RtspHandshake, io_code(&e), e.to_string()))?;
            parts.audio_pinger = Some(
                ping::Pinger::start(
                    "AudioPing",
                    &socket,
                    audio_target,
                    handshake.audio_ping_payload(),
                )
                .map_err(|e| fail(Stage::RtspHandshake, io_code(&e), e.to_string()))?,
            );
            parts.audio_socket = Some(socket);
        }
    }
    let outcome = handshake.finish().map_err(rtsp_fail)?;
    if let Some(reason) = outcome.packed_ten_bit_dropped() {
        listener.warn(&format!("Packed 4:4:4: {reason}; streaming 8-bit SDR"));
    }
    listener.host_control_messages(&outcome.host_control_messages);
    listener.capture_timing(outcome.capture_timing);
    listener.host_packed444_modes(outcome.host_packed444_modes);
    listener.host_dolby(outcome.host_dolby);
    let mut hdr_format = outcome.hdr_format;
    if outcome.dolby_vision_full_range {
        hdr_format |= rubylight_protocol::hdr::DV_81_FULL_RANGE;
    }
    if outcome.packed_hdr10_plus {
        hdr_format |= rubylight_protocol::hdr::PACKED_HDR10_PLUS;
    }
    listener.announced_hdr_format(hdr_format);
    listener.stage_complete(Stage::RtspHandshake);
    check_interrupt(Stage::RtspHandshake)?;
    ping_audio_after_play(parts.audio_pinger.as_ref());

    listener.stage_starting(Stage::ControlStreamInit);
    let caps = HostCapabilities {
        app_version: outcome.app_version,
        feature_flags: outcome.sunshine_feature_flags,
        encryption_enabled: outcome.encryption_enabled,
        control_messages: outcome.host_control_messages.clone(),
        client_roaming: outcome.host_roaming,
        direct_input: outcome.host_direct_input,
        progress_ping: outcome.progress_ping,
        cursor_shape_large: config.cursor_shape_large,
        cursor_state: config.cursor_state,
    };
    if !caps.encrypted_control() {
        return Err(fail(
            Stage::ControlStreamInit,
            error::UNUSABLE_ANSWER,
            "the host's control stream generation is not supported (GFE before 3.22)".into(),
        ));
    }
    let mut driver_config = DriverConfig::new(net::media_target(remote, outcome.control_port));
    // Bound where the media are: a roam moves them all together (`roam::Roamer`).
    let roaming = config.roaming.enabled && outcome.host_roaming;
    driver_config.local = Some(local);
    driver_config.outside = outcome.config.location == StreamLocation::Remote;
    driver_config.roaming = config.roaming.enabled;
    driver_config.interrupt = Some(interrupt.clone());
    if roaming {
        driver_config.roam_seq = roam::launch_seq(&outcome.config.remote_input_aes_key);
    }
    driver_config.connect_data = outcome.control_connect_data;
    driver_config.network_grace = config.network_grace;
    driver_config.unbatched_input = config.unbatched_input;
    driver_config.ps_speaker = outcome.ps_speaker_pcm;
    driver_config.input_disabled = no_input;
    driver_config.frame_warp = config.frame_warp.clone().filter(|_| !no_input);
    driver_config.warn = driver::Warn::new({
        let shared = parts.shared.clone();
        move |message| shared.warn(message)
    });
    listener.stage_complete(Stage::ControlStreamInit);

    listener.stage_starting(Stage::VideoStreamInit);
    let stream = &outcome.config;
    let video_encrypted = outcome.encryption_enabled & sdp::SS_ENC_VIDEO != 0;
    let mut receiver = VideoReceiver::new(VideoConfig {
        format: outcome.negotiated_video_format,
        packet_size: stream.packet_size as usize,
        app_version: outcome.app_version,
        rfi: outcome.reference_frame_invalidation_enabled(),
        pyrowave_records: outcome.pyrowave_records_enabled,
        colorspace: stream.color_space as u8,
        encryption_key: video_encrypted.then_some(stream.remote_input_aes_key),
        early_chunks: video_decoder.wants_early_chunks(),
        capture_timing: outcome.capture_timing,
    });
    if outcome.fec_gf16 {
        receiver.enable_gf16();
        parts
            .shared
            .log("GF(2^16) Leopard-RS video FEC is on for this stream");
    }
    let key_id = u32::from_be_bytes(stream.remote_input_aes_iv[..4].try_into().expect("4 bytes"));
    let chacha_session_key = (outcome.cipher_choice
        == rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305)
        .then(|| {
            *rubylight_wire::aead_media::derive_chacha20_session_key(
                &stream.remote_input_aes_key,
                key_id,
            )
        });
    if video_encrypted && let Some(key) = chacha_session_key {
        receiver.enable_chacha20(key);
        parts
            .shared
            .log("ChaCha20-Poly1305 video encryption is on for this stream");
    }
    // The host runs congestion control on per-packet arrivals (0x5547).
    if caps.supports_control_message(
        rubylight_protocol::transport_feedback::TRANSPORT_FEEDBACK_MESSAGE_TYPE,
    ) {
        receiver.enable_transport_feedback();
        parts
            .shared
            .log("Video arrival feedback is on: the host adapts to the network from it");
    }
    let video_shared = Arc::new(
        video::VideoShared::with_queue_bound(receiver, config.decode_queue_bound)
            .with_launch(timeline.clone(), parts.shared.clone()),
    );
    if video_shared.queue.bound() != DECODE_UNIT_QUEUE_BOUND {
        parts.shared.log(&format!(
            "Decode queue holds up to {} frames (setting); a decoder that takes frames directly has none",
            video_shared.queue.bound()
        ));
    }
    parts.video_shared = Some(video_shared.clone());
    listener.stage_complete(Stage::VideoStreamInit);

    listener.stage_starting(Stage::InputStreamInit);
    listener.stage_complete(Stage::InputStreamInit);

    listener.stage_starting(Stage::ControlStreamStart);
    let options = SessionOptions {
        reference_frame_invalidation: outcome.reference_frame_invalidation_enabled(),
        fec_summaries: outcome.fec_summaries,
        capture_timing: outcome.capture_timing,
        chacha20_key: chacha_session_key,
        idr_request_interval: config.idr_request_interval,
    };
    let (client, control) = timeline
        .step("control", || {
            driver::connect(driver_config, caps, &stream.remote_input_aes_key, options)
        })
        .map_err(|e| {
            let code = match &e {
                driver::ConnectError::Io(io) => io_code(io),
                _ => error::FAILED,
            };
            fail(Stage::ControlStreamStart, code, e.to_string())
        })?;
    parts.control = Some(control.clone().into());
    if let Some(warp) = config.frame_warp.as_ref().filter(|_| !no_input) {
        if stream.fps > 0 {
            warp.set_fps(stream.fps as f32);
        }
        if let (Ok(width), Ok(height)) = (u16::try_from(stream.width), u16::try_from(stream.height))
        {
            warp.set_picture(width, height);
        }
        let (warps, covers) = (warp.warps(), warp.covers());
        warp.keep_offered(&outcome.host_control_messages);
        // A host that did not announce the meta (0x5549) refuses the request here: nothing goes
        // out, and the stream runs without Frame Warp.
        if warps {
            match control.send(ClientMessage::FrameWarpRequest(warp.request(true))) {
                Ok(()) => listener
                    .log("Frame Warp: asked the host for its model, tags, HUD mask and meta"),
                Err(error) => listener.log(&format!(
                    "Frame Warp: the host does not offer it ({error:?})"
                )),
            }
        }
        if covers {
            let request = rubylight_protocol::motion_cover::Request { enabled: true };
            match control.send(ClientMessage::MotionCoverRequest(request)) {
                Ok(()) => listener.log("Motion cover: asked the host how the pictures move"),
                Err(error) => listener.log(&format!(
                    "Motion cover: the host does not offer it ({error:?})"
                )),
            }
        }
    }
    let events = parts.shared.clone();
    let ended = control.clone();
    let hdr_video = video_shared.clone();
    // Set once the streams run. Only the roamer moves sockets, so a roam that commits before
    // it exists left nothing behind.
    let roamed_by = Arc::new(OnceLock::<Arc<roam::Roamer>>::new());
    let roamed = roamed_by.clone();
    parts.control_thread = Some(
        std::thread::Builder::new()
            .name("ControlRecv".into())
            .spawn(move || {
                events.prioritize_thread();
                client.run_with_display_wake(!no_input, |event| match event {
                    ControlEvent::Terminated { error } if ended.gave_up() => {
                        events.host_gave_up(error)
                    }
                    ControlEvent::Terminated { error } => events.terminate(error),
                    event => {
                        if let ControlEvent::HdrMode { enabled, .. } = event {
                            hdr_video
                                .receiver
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .set_hdr_active(enabled);
                        }
                        if let ControlEvent::Roam(RoamEvent::Roamed { .. }) = event
                            && let Some(roamer) = roamed.get()
                        {
                            roamer.roamed();
                        }
                        if let ControlEvent::LinkNotice(notice) = event
                            && let Some(trial) = events.packet_trial.lock().unwrap().as_mut()
                        {
                            trial.note_rate(notice);
                        }
                        events.listener.control_event(event);
                    }
                })
            })
            .map_err(|e| fail(Stage::ControlStreamStart, io_code(&e), e.to_string()))?,
    );
    listener.stage_complete(Stage::ControlStreamStart);
    check_interrupt(Stage::ControlStreamStart)?;

    // Input-only sessions never set up or clean up the decoder and renderer. They still ping
    // the video port: Vibepollo and Apollo hosts run their video thread regardless and end
    // the session when the first ping does not arrive within ten seconds.
    listener.stage_starting(Stage::VideoStreamStart);
    let video_buffer = crate::video::recv_buffer_size(
        stream.bitrate_kbps.max(0) as u32,
        stream.packet_size as usize,
    );
    let video_target = net::media_target(remote, outcome.video_port);
    let mut renderer = audio_renderer;
    let codec = match outcome.audio_codec {
        0 => rubylight_protocol::audio_ext::CODEC_OPUS,
        codec => codec,
    };
    let pcm_format = (codec == rubylight_protocol::audio_ext::CODEC_PCM)
        .then_some(outcome.audio_pcm_format)
        .flatten();
    let packet_us = crate::audio::passthrough::packet_us(
        codec,
        stream.audio.channel_count,
        u32::from(outcome.audio_packet_duration_ms),
        pcm_format,
    );
    let duration = if pcm_format.is_some() {
        ((packet_us + 500) / 1000).max(1)
    } else {
        crate::audio::passthrough::packet_ms(
            codec,
            stream.audio.channel_count,
            u32::from(outcome.audio_packet_duration_ms),
        )
    };
    let opus = match (
        outcome.high_quality_surround_enabled,
        outcome.opus.high_quality,
    ) {
        (true, Some(high)) => high,
        _ => outcome.opus.normal,
    };
    let hires_frames = pcm_format
        .and_then(|fmt| fmt.frames_per_packet(stream.audio.channel_count as u8))
        .map(|n| n as u32);
    let samples_per_frame = hires_frames.unwrap_or(48 * duration);
    let audio_setup = AudioSetup {
        configuration: stream.audio,
        opus,
        codec,
        packet_duration_ms: duration,
        samples_per_frame,
        pcm_format,
    };
    if !config.input_only || config.speakers_only {
        parts.audio_shared.set_timing(
            duration,
            packet_us,
            pcm_format
                .zip(hires_frames)
                .map(|(fmt, frames)| (fmt.rate_hz, frames)),
        );
    }
    let mut audio_init = None;
    if config.input_only {
        // Pings are best effort: a refused or failed send is ignored, nothing reads replies.
        match net::bind_udp(
            local,
            0,
            Qos::Video,
            stream.location,
            config.network_priority,
            |m| listener.warn(m),
        )
        .and_then(|socket| {
            socket.connect(video_target)?;
            ping::Pinger::start(
                "VideoPing",
                &socket,
                video_target,
                outcome.video_ping_payload,
            )
        }) {
            Ok(pinger) => parts.video_pinger = Some(pinger),
            Err(e) => listener.warn(&format!("Could not start the input-only video ping: {e}")),
        }
    } else {
        let mut decoder = video_decoder;
        let coded = if stream.experimental_packed_444 {
            rubylight_protocol::packed444::Geometry::new(stream.width as u32, stream.height as u32)
                .expect("validated packed geometry")
                .coded_size()
        } else {
            (stream.width as u32, stream.height as u32)
        };
        let setup = VideoSetup {
            format: outcome.negotiated_video_format,
            width: coded.0 as i32,
            height: coded.1 as i32,
            fps: stream.fps,
            chroma_packing: if stream.experimental_packed_444 {
                stream.packed444_version
            } else {
                0
            },
            logical_width: stream.width,
            logical_height: stream.height,
            color_space: stream.color_space,
            color_range: stream.color_range,
        };
        let video_fail = |code: i32, message: String| fail(Stage::VideoStreamStart, code, message);
        let socket = match net::bind_udp_sized(
            local,
            video_buffer,
            Qos::Video,
            stream.location,
            config.network_priority,
            |m| listener.warn(m),
        )
        .and_then(|(socket, buffer)| {
            socket.connect(video_target)?;
            Ok((socket, buffer))
        }) {
            Ok((socket, buffer)) => {
                if let Some(buffer) = buffer {
                    let text = buffer.describe("Video");
                    if buffer.short() {
                        listener.warn(&text)
                    } else {
                        listener.log(&text)
                    }
                }
                parts.video_receive_buffer = buffer;
                socket
            }
            Err(e) => {
                return Err(video_fail(io_code(&e), e.to_string()));
            }
        };
        let start = video::VideoStart {
            socket,
            target: video_target,
            ping_payload: outcome.video_ping_payload,
            direct_submit: outcome.video_capabilities & sdp::CAPABILITY_DIRECT_SUBMIT != 0,
            receive_coalescing: config.receive_coalescing,
            next_socket: parts.video_next_socket.clone(),
            fps: stream.fps,
            idr_request_interval: config.idr_request_interval,
            first_video_wait: config.first_video_wait,
            uplink_keepawake: (outcome.wifi_keepawake_ms > 0).then_some(Duration::from_millis(
                u64::from(rubylight_protocol::wifi_keepawake::UPLINK_INTERVAL_MS),
            )),
            recovery: Some(super::source_recovery::MediaSourceRecovery {
                target: video_target,
                local,
                buffer: video_buffer,
                qos: Qos::Video,
                location: stream.location,
                network_priority: config.network_priority,
                control: control.clone(),
                ping: None,
                after: super::source_recovery::SILENT_MEDIA_RECOVERY_AFTER,
            }),
        };
        let (mut video, pending) =
            video::VideoStream::listen(start, video_shared, parts.shared.clone(), control.clone())
                .map_err(|e| video_fail(io_code(&e), e.to_string()))?;
        // A shared media load (webOS) establishes the audio mode in
        // decoder.setup. Only an independent renderer may open concurrently.
        let result = std::thread::scope(|scope| {
            let sound = if renderer.independent_init() {
                std::thread::Builder::new()
                    .name("AudioInit".into())
                    .spawn_scoped(scope, || {
                        timeline.step("audio", || renderer.init(&audio_setup))
                    })
                    .ok()
            } else {
                None
            };
            let result = timeline
                .step("decoder", || decoder.setup(&setup))
                .map_err(|code| video_fail(code, "the video decoder setup failed".into()))
                .and_then(|()| {
                    timeline.step("decoder start", || decoder.start());
                    video
                        .attach(pending, decoder)
                        .map_err(|e| video_fail(io_code(&e), e.to_string()))
                });
            audio_init = sound.map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            });
            result
        });
        parts.video = Some(video);
        if let Err(error) = result {
            if audio_init == Some(Ok(())) {
                parts.audio_renderer = Some(renderer);
            }
            return Err(error);
        }
    }
    listener.stage_complete(Stage::VideoStreamStart);

    listener.stage_starting(Stage::AudioStreamStart);
    if !config.input_only || config.speakers_only {
        let audio_fail = |code: i32, message: String| fail(Stage::AudioStreamStart, code, message);
        let init =
            audio_init.unwrap_or_else(|| timeline.step("audio", || renderer.init(&audio_setup)));
        if let Err(code) = init {
            return Err(audio_fail(code, "the audio renderer init failed".into()));
        }
        renderer.start();
        let media_suite = if outcome.cipher_choice
            == rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305
        {
            rubylight_wire::aead_media::MediaSuite::ChaCha20Poly1305
        } else {
            rubylight_wire::aead_media::MediaSuite::Aes128Gcm
        };
        let mut receiver = AudioReceiver::new(AudioConfig {
            packet_duration_ms: duration,
            encryption: outcome.audio_encryption_enabled.then_some(AudioEncryption {
                key: stream.remote_input_aes_key,
                iv: stream.remote_input_aes_iv,
            }),
        });
        if pcm_format.is_some() {
            receiver.set_timestamp_step(samples_per_frame);
            receiver.set_packet_duration_us(packet_us);
        }
        let chunked_dolby = matches!(
            codec,
            rubylight_protocol::audio_ext::CODEC_AC3 | rubylight_protocol::audio_ext::CODEC_EAC3
        ) && !outcome.audio_unchunked;
        if outcome.audio_aead && !chunked_dolby && outcome.audio_encryption_enabled {
            receiver.enable_aead(media_suite, stream.remote_input_aes_key, key_id);
            parts
                .shared
                .log("Authenticated AEAD audio encryption is on for this stream");
        }
        if matches!(
            codec,
            rubylight_protocol::audio_ext::CODEC_AC3 | rubylight_protocol::audio_ext::CODEC_EAC3
        ) {
            if outcome.audio_unchunked {
                receiver.unchunked_frames();
            } else {
                receiver.assemble_frames();
            }
        }
        let Some(socket) = parts.audio_socket.as_ref() else {
            parts.audio_renderer = Some(renderer);
            return Err(audio_fail(
                error::FAILED,
                "no audio port was negotiated".into(),
            ));
        };
        let audio_target = net::media_target(remote, outcome.audio_port);
        parts.audio = Some(
            audio_recv::start_with_recovery(
                socket,
                parts.audio_next_socket.clone(),
                receiver,
                renderer,
                stream.audio_capabilities & sdp::CAPABILITY_DIRECT_SUBMIT != 0,
                parts.audio_shared.clone(),
                parts.shared.clone(),
                Some(super::source_recovery::MediaSourceRecovery {
                    target: audio_target,
                    local,
                    buffer: AUDIO_RECV_BUFFER,
                    qos: Qos::Audio,
                    location: stream.location,
                    network_priority: config.network_priority,
                    control: control.clone(),
                    ping: parts.audio_pinger.as_ref().map(ping::Pinger::handle),
                    after: super::source_recovery::SILENT_MEDIA_RECOVERY_AFTER,
                }),
            )
            .map_err(|e| audio_fail(io_code(&e), e.to_string()))?,
        );
    }
    listener.stage_complete(Stage::AudioStreamStart);

    listener.stage_starting(Stage::InputStreamStart);
    // The microphone comes up with the last stage; failing costs only the microphone.
    match microphone_wanted(
        if config.speakers_only {
            0
        } else {
            outcome.mic_port
        },
        outcome.encryption_enabled,
        config.remote_monitor,
    ) {
        Ok(false) => {}
        Err(why) => listener.log(why),
        Ok(true) => {
            if let Some(socket) =
                open_microphone_socket(local, stream.location, config.network_priority, listener)
            {
                let mic_suite = if outcome.cipher_choice
                    == rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305
                {
                    rubylight_wire::aead_media::MediaSuite::ChaCha20Poly1305
                } else {
                    rubylight_wire::aead_media::MediaSuite::Aes128Gcm
                };
                *parts.microphone.lock().unwrap_or_else(|p| p.into_inner()) = Some(Microphone {
                    socket,
                    target: net::media_target(remote, outcome.mic_port),
                    cipher: aes::Aes128::new(&stream.remote_input_aes_key.into()),
                    key_id,
                    sequence: 0,
                    single_pkcs7: outcome.mic_single_pkcs7,
                    aead: outcome.audio_aead.then(|| {
                        Box::new(rubylight_wire::aead_media::MicAeadSealer::new(
                            mic_suite,
                            &stream.remote_input_aes_key,
                            key_id,
                        ))
                    }),
                    aead_buf: Vec::new(),
                    started: Instant::now(),
                    packet: [0u8; microphone::MAX_PACKET_BYTES],
                });
            }
        }
    }
    if control.roaming() {
        let video = parts
            .video
            .as_ref()
            .and_then(video::VideoStream::ping_handle)
            .or_else(|| parts.video_pinger.as_ref().map(ping::Pinger::handle));
        let paths = vec![
            roam::MediaPath {
                qos: Qos::Video,
                buffer: video_buffer,
                target: video_target,
                ping: video,
                receive: parts
                    .video
                    .is_some()
                    .then(|| parts.video_next_socket.clone()),
            },
            roam::MediaPath {
                qos: Qos::Audio,
                buffer: AUDIO_RECV_BUFFER,
                target: net::media_target(remote, outcome.audio_port),
                ping: parts.audio_pinger.as_ref().map(ping::Pinger::handle),
                receive: parts
                    .audio
                    .is_some()
                    .then(|| parts.audio_next_socket.clone()),
            },
        ];
        let roamer = roam::Roamer::new(
            parts.shared.clone(),
            control.clone(),
            roam::Start {
                remote: net::with_port(remote, rtsp_port),
                local,
                location: stream.location,
            },
            config.roaming,
            paths,
            parts.microphone.clone(),
        );
        parts.roam_poll = Some(
            roamer
                .start_poll()
                .map_err(|e| fail(Stage::InputStreamStart, io_code(&e), e.to_string()))?,
        );
        let _ = roamed_by.set(roamer.clone());
        parts.roamer = Some(roamer);
        listener.log("Roaming: on");
    } else if outcome.host_roaming && !config.roaming.enabled {
        listener.log("Roaming: off in the client's settings");
    }
    listener.stage_complete(Stage::InputStreamStart);
    parts.outcome = Some(NegotiatedStream::from(&outcome));

    listener.connection_started();
    Ok(())
}

pub fn rtsp_error_code(error: &RtspError) -> i32 {
    match error {
        RtspError::Status { code, .. } => *code,
        RtspError::Io(e) => e.raw_os_error().unwrap_or(error::FAILED),
        RtspError::PackedRefused(_) => error::PACKED_444_REFUSED,
        RtspError::Interrupted => error::FAILED,
        RtspError::Malformed(_)
        | RtspError::Encryption(_)
        | RtspError::Unsupported(_)
        | RtspError::InvalidConfig(_) => error::UNUSABLE_ANSWER,
    }
}
