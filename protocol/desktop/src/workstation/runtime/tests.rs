//! Unit tests for the desktop workstation runtime (`workstation::runtime`).

use super::*;
use crate::workstation::windows::test_backend::{FakeWindowBackend, picture};
use nightjar_core::work_clipboard::Item;
use nightjar_core::work_connection::{ServerTransport, loopback::LoopbackWorkServer};
use nightjar_core::work_input::Event as WireInputEvent;
use nightjar_desktop_media::workstation::audio::WORK_PLAYBACK_BLOCK_SAMPLES;
use nightjar_policy::workstation::windows::{Incarnation, Rect, Surface, SurfaceKind, WindowId};
use sdl3_sys::everything::*;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

mod typing;

/// Static RSA-2048 host identity fixture (avoids per-test key generation).
fn test_server_identity() -> ClientIdentity {
    static IDENTITY: std::sync::OnceLock<ClientIdentity> = std::sync::OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            ClientIdentity::from_pem(
                "fedcba9876543210",
                include_str!("../../../../client/tests/fixtures/tls/host.pem"),
                include_str!("../../../../client/tests/fixtures/tls/host.key"),
            )
            .expect("static host TLS fixture")
        })
        .clone()
}

/// Static RSA-2048 client identity fixture distinct from the host fixture.
fn test_client_identity() -> ClientIdentity {
    static IDENTITY: std::sync::OnceLock<ClientIdentity> = std::sync::OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            ClientIdentity::from_pem(
                "0123456789abcdef",
                include_str!("../../../../client/tests/fixtures/tls/client.pem"),
                include_str!("../../../../client/tests/fixtures/tls/client.key"),
            )
            .expect("static client TLS fixture")
        })
        .clone()
}

/// Third distinct RSA-2048 identity fixture for certificate-mismatch checks.
fn test_other_identity() -> ClientIdentity {
    static IDENTITY: std::sync::OnceLock<ClientIdentity> = std::sync::OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            ClientIdentity::from_pem(
                "1122334455667788",
                include_str!("../../../../client/tests/fixtures/tls/other.pem"),
                include_str!("../../../../client/tests/fixtures/tls/other.key"),
            )
            .expect("static other TLS fixture")
        })
        .clone()
}

fn test_peer_identities() -> (ClientIdentity, ClientIdentity) {
    (test_server_identity(), test_client_identity())
}

fn bind_loopback(server_id: &ClientIdentity, client_id: &ClientIdentity) -> LoopbackWorkServer {
    LoopbackWorkServer::bind(
        server_id,
        client_id.certificate_der().to_vec(),
        vec![nightjar_core::work_connection::ALPN.to_vec()],
    )
    .unwrap()
}

fn send_reply(send: &mut dyn FnMut(&[u8]) -> bool, reply: &[u8]) -> Result<(), WireError> {
    if !send(reply) {
        return Err(WireError::Unavailable);
    }
    Ok(())
}

fn poll_while<B: NativeWindowBackend, S: WindowedWorkVideoSink>(
    runtime: &mut WorkSessionRuntime<B>,
    sink: &mut S,
    mut keep_polling: impl FnMut(&WorkSessionRuntime<B>) -> bool,
) {
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < deadline && keep_polling(runtime) {
        let _ = runtime.poll_channels_or_teardown(sink);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn test_ticket_on(port: u16) -> AttachmentTicket {
    let mut ticket = test_ticket();
    ticket.work_port = port;
    ticket
}

fn test_ticket_with(token: &str, port: u16) -> AttachmentTicket {
    let mut ticket = test_ticket_on(port);
    ticket.attachment_token = token.into();
    ticket
}

fn test_record(cert_pem: &str) -> HostRecord {
    HostRecord {
        unique_id: "pc-work-1".into(),
        name: "WorkstationPC".into(),
        address: "127.0.0.1".into(),
        http_port: 47989,
        https_port: 47984,
        server_certificate: Some(cert_pem.to_owned()),
        ..Default::default()
    }
}

fn test_ticket() -> AttachmentTicket {
    AttachmentTicket {
        resume_binding: Some("fee1471200c4413891d90e8c64980b17".into()),
        attachment_token: "work_tok_abc123".into(),
        generation: 11,
        role: WireRole::Control,
        scope: "7".into(),
        work_alpn: WORK_ALPN.into(),
        work_port: 47991,
    }
}

fn sample_surface(window: u64, kind: SurfaceKind, parent: Option<SurfaceKey>) -> Surface {
    Surface {
        key: SurfaceKey::new(WindowId::new(window), Incarnation::new(1)),
        kind,
        parent,
        modal: kind == SurfaceKind::Dialog,
        bounds: Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        scale_pct: 100,
    }
}

fn sample_video_track(window: u64, width: u32, height: u32) -> Track {
    Track {
        window,
        incarnation: 1,
        base: 1,
        x: 0,
        y: 0,
        width,
        height,
        scale_pct: 100,
        video_width: width,
        video_height: height,
        format: 0x0100, // HEVC
        colorspace: 1,
        hdr: false,
        packing: 0,
        full_range: false,
    }
}

/// Consumes the initial `RWBN` kind 5/6 video bind sent by `dial_and_attach` on a
/// loopback `ServerTransport` without sending frames yet, returning the derived
/// AES-128-GCM track keys.
fn server_accept_video_bind_only(
    transport: &mut ServerTransport,
    token: &str,
    generation: u64,
    id: [u8; 16],
    tracks: &[Track],
) -> Vec<[u8; 16]> {
    let raw = transport.receive().expect("initial RWBN video bind");
    assert!(
        raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)),
        "expected RWBN video bind (kind 5/6), got {:?}",
        raw.get(..6)
    );
    answer_video_bind(transport, token, generation, id, tracks)
}

/// The PC's yes to the request for its windows that it has just received.
fn answer_video_bind(
    transport: &mut ServerTransport,
    token: &str,
    generation: u64,
    id: [u8; 16],
    tracks: &[Track],
) -> Vec<[u8; 16]> {
    let mut keys = Vec::new();
    transport
        .respond(|srv, req_raw, send| -> Result<(), WireError> {
            let verified = srv.receive(token, generation, req_raw)?;
            let (streams, reply) = verified.video(id, tracks, &[], None)?;
            for s in streams {
                keys.push(*s.key);
            }
            send_reply(send, &reply)
        })
        .expect("respond video bind");
    keys
}

/// Consumes the initial `RWBN` kind 5/6 video bind AND immediately delivers one
/// real AES-128-GCM sealed `RWVD` HEVC IDR keyframe per track so every loopback
/// test establishes presentation receipts through the authentic `work_video` path.
fn server_accept_video_bind(
    transport: &mut ServerTransport,
    token: &str,
    generation: u64,
    id: [u8; 16],
    tracks: &[Track],
) -> Vec<[u8; 16]> {
    let keys = server_accept_video_bind_only(transport, token, generation, id, tracks);
    send_first_pictures(transport, generation, tracks, &keys);
    keys
}

fn send_first_pictures(
    transport: &mut ServerTransport,
    generation: u64,
    tracks: &[Track],
    keys: &[[u8; 16]],
) {
    const HEVC_IDR: &[u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
    for (track, key) in tracks.iter().zip(keys.iter()) {
        for rec in test_aes_gcm::build_rwvd_idr_records(
            generation,
            track.window,
            track.incarnation,
            key,
            1,
            HEVC_IDR,
        ) {
            transport.send(&rec).expect("send initial RWVD IDR");
        }
    }
}

/// File 501 of the PC's share 7, as its folder lists it.
fn pc_file(name: &str, payload: &[u8]) -> FileEntrySummary {
    FileEntrySummary {
        entry_id: 501,
        name: name.into(),
        is_dir: false,
        size: payload.len() as u64,
        version: 4,
        modified_unix_ms: 1_766_000_000_000,
        sha256: Some(crate::workstation::files::sha256_to_hex(&fingerprint(
            payload,
        ))),
    }
}

/// The download of [`pc_file`] as the PC accepts it.
fn pc_file_download(payload: &[u8]) -> work_files::File {
    work_files::File {
        direction: FileDirection::Download,
        share: 7,
        source: 501,
        version: 4,
        destination: 501,
        size: payload.len() as u64,
        sha256: fingerprint(payload),
    }
}

const TEXT: ClipboardAccess = ClipboardAccess {
    read: true,
    write: true,
    files_read: false,
    files_write: false,
};
const TEXT_READ_ONLY: ClipboardAccess = ClipboardAccess {
    write: false,
    ..TEXT
};
const TEXT_AND_FILES: ClipboardAccess = ClipboardAccess {
    files_read: true,
    files_write: true,
    ..TEXT
};

/// A PC on this device's loopback: its Work server, a ticket and the record for it, and the
/// identity it expects.
fn loopback_pc() -> (
    LoopbackWorkServer,
    AttachmentTicket,
    HostRecord,
    ClientIdentity,
) {
    let (server_id, client_id) = test_peer_identities();
    let server = bind_loopback(&server_id, &client_id);
    let ticket = test_ticket_on(server.port());
    let record = test_record(server_id.certificate_pem());
    (server, ticket, record, client_id)
}

#[track_caller]
fn accept(server: LoopbackWorkServer, token: &str, generation: u64) -> ServerTransport {
    server
        .accept_transport(token, generation, std::time::Duration::from_secs(5))
        .expect("accept the Work connection")
}

/// `server_accept_video_bind` for the one 1280x720 desktop window most tests show.
#[track_caller]
fn accept_desktop(
    transport: &mut ServerTransport,
    token: &str,
    generation: u64,
    id: u8,
) -> Vec<[u8; 16]> {
    let tracks = [sample_video_track(10, 1280, 720)];
    server_accept_video_bind(transport, token, generation, [id; 16], &tracks)
}

/// Drains until `work_video` binds AND every host-authenticated surface has
/// decoded and presented a real `RWVD` frame through the native sink.
fn drain_video_bind<S: WindowedWorkVideoSink>(
    runtime: &mut WorkSessionRuntime<FakeWindowBackend>,
    sink: &mut S,
) {
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < deadline {
        let ready = !runtime.pending_video_negotiation()
            && runtime.has_video_receiver()
            && runtime.windows().surface_count() > 0
            && runtime.windows().surface_keys().into_iter().all(|k| {
                runtime
                    .windows()
                    .descriptor(k)
                    .is_some_and(|d| d.presented_revision.is_some())
            });
        if ready {
            break;
        }
        let _ = runtime.poll_channels_or_teardown(sink);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        !runtime.pending_video_negotiation() && runtime.has_video_receiver(),
        "video RWBN bind should complete"
    );
    assert!(
        runtime.windows().surface_count() > 0
            && runtime.windows().surface_keys().into_iter().all(|k| runtime
                .windows()
                .descriptor(k)
                .is_some_and(|d| d.presented_revision.is_some())),
        "initial RWVD frames should establish real presentation receipts"
    );
}

fn settle_loopback_channels(
    runtime: &mut WorkSessionRuntime<FakeWindowBackend>,
    sink: &mut NoopVideoSink,
) {
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < deadline && runtime.has_in_flight_rwbn() {
        let _ = runtime.poll_channels_or_teardown(sink);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        !runtime.has_in_flight_rwbn(),
        "loopback control channels should settle before file negotiation"
    );
}

fn connect(
    ticket: AttachmentTicket,
    record: &HostRecord,
    client_id: &ClientIdentity,
) -> Result<WorkSessionRuntime<FakeWindowBackend>, String> {
    let backend = FakeWindowBackend::default();
    WorkSessionRuntime::connect_from_ticket(1, ticket, record, client_id, backend)
}

fn reattach(
    detached: DetachedWorkSession,
    ticket: AttachmentTicket,
    record: &HostRecord,
    client_id: &ClientIdentity,
) -> Result<(WorkSessionRuntime<FakeWindowBackend>, bool), String> {
    let backend = FakeWindowBackend::default();
    WorkSessionRuntime::reattach_from_ticket(1, detached, ticket, record, client_id, backend, false)
}

/// The host's yes to the input bind it has just received.
fn accept_input(
    transport: &mut ServerTransport,
    token: &str,
    generation: u64,
    id: [u8; 16],
) -> Result<(), WireError> {
    transport.respond(|srv, raw, send| -> Result<(), WireError> {
        let verified = srv.receive(token, generation, raw)?;
        let (_channel, reply) = verified.input(id)?;
        send_reply(send, &reply)
    })
}

fn connect_file_session(
    ticket: AttachmentTicket,
    record: &HostRecord,
    client_id: &ClientIdentity,
    file_cancel: bool,
) -> (WorkSessionRuntime<FakeWindowBackend>, NoopVideoSink) {
    let mut rt = connect(ticket, record, client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    rt.set_capabilities(WorkstationCapabilities {
        files_download: true,
        file_cancel,
        ..Default::default()
    });
    rt.sync_file_grants(true, true);
    settle_loopback_channels(&mut rt, &mut sink);
    (rt, sink)
}

// Moonlight RTP/NV video packetizer for loopback tests, sealed with `nightjar_core::crypto::Gcm`.
mod test_aes_gcm {
    /// Builds real AES-128-GCM encrypted `RWVD` datagrams for one HEVC/H264 IDR frame.
    pub fn build_rwvd_idr_records(
        generation: u64,
        window: u64,
        incarnation: u64,
        key: &[u8; 16],
        frame_num: u32,
        bitstream: &[u8],
    ) -> Vec<Vec<u8>> {
        const PACKET_SIZE: usize = 1392;
        let gcm = nightjar_core::crypto::Gcm::new(key);
        let slice = PACKET_SIZE - 16;
        let mut data = vec![1, 0, 0, 2]; // FrameType::Idr = 2
        let total = bitstream.len() + 8;
        let last = if total.is_multiple_of(slice) {
            slice
        } else {
            total % slice
        };
        data.extend_from_slice(&(last as u16).to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(bitstream);
        let count = total.div_ceil(slice);
        let mut records = Vec::with_capacity(count);
        for i in 0..count {
            let stream_index = frame_num.saturating_sub(1) * 1024 + i as u32;
            let mut pkt = vec![0u8; PACKET_SIZE + 16];
            pkt[16..20].copy_from_slice(&(stream_index << 8).to_le_bytes());
            pkt[24] = 1 | if i == 0 { 4 } else { 0 } | if i == count - 1 { 2 } else { 0 };
            pkt[26] = 0x10;
            let chunk = &data[(i * slice).min(data.len())..((i + 1) * slice).min(data.len())];
            pkt[32..32 + chunk.len()].copy_from_slice(chunk);
            pkt[0] = 0x90;
            pkt[2..4].copy_from_slice(&((100 + stream_index % 60_000) as u16).to_be_bytes());
            pkt[4..8].copy_from_slice(&(frame_num * 1500).to_be_bytes());
            pkt[20..24].copy_from_slice(&frame_num.to_le_bytes());
            let info = ((i as u32) << 12) | ((count as u32) << 22);
            pkt[28..32].copy_from_slice(&info.to_le_bytes());

            let mut iv = [0u8; 12];
            iv[..8].copy_from_slice(&(((frame_num as u64) << 16) | (i as u64)).to_le_bytes());
            let tag = gcm.seal_in_place(&iv, &mut pkt).expect("seal RWVD packet");
            let mut rec = Vec::with_capacity(32 + 32 + pkt.len());
            rec.extend_from_slice(b"RWVD\x01\0\0\0");
            rec.extend_from_slice(&generation.to_le_bytes());
            rec.extend_from_slice(&window.to_le_bytes());
            rec.extend_from_slice(&incarnation.to_le_bytes());
            rec.extend_from_slice(&iv);
            rec.extend_from_slice(&frame_num.to_le_bytes());
            rec.extend_from_slice(&tag);
            rec.extend_from_slice(&pkt);
            records.push(rec);
        }
        records
    }
}

#[test]
fn tls_endpoint_enforces_alpn_pinned_cert_and_redacts_secrets() {
    let id = test_client_identity();
    let record = test_record(id.certificate_pem());
    let mut ticket = test_ticket();

    let ep = WorkTlsEndpoint::prepare(&ticket, &record, &id).unwrap();
    assert_eq!(ep.alpn, WORK_ALPN);
    assert_eq!(ep.work_port, 47991);
    assert!(ep.tls_1_3_only);
    assert!(ep.resumption_disabled);
    assert!(ep.early_data_disabled);
    assert!(!format!("{ep:?}").contains("work_tok_abc123"));

    // Wrong ALPN rejected.
    ticket.work_alpn = "h2".into();
    assert!(WorkTlsEndpoint::prepare(&ticket, &record, &id).is_err());

    // Missing host cert rejected.
    ticket.work_alpn = WORK_ALPN.into();
    let mut unpaired = record.clone();
    unpaired.server_certificate = None;
    assert!(WorkTlsEndpoint::prepare(&ticket, &unpaired, &id).is_err());
}

#[test]
fn focus_loss_release_input_handoff_and_revocation_clear_frames_keys_audio_and_clipboard() {
    let id = test_client_identity();
    let record = test_record(id.certificate_pem());
    let ticket = test_ticket();
    let mut runtime =
        WorkSessionRuntime::open_from_ticket(1, ticket, &record, &id, FakeWindowBackend::default())
            .unwrap();
    let mut sink = NoopVideoSink::default();

    let app = sample_surface(10, SurfaceKind::Application, None);
    runtime.switch_presentation(PresentationMode::AppWindows);
    runtime
        .reconcile_snapshot(
            SurfaceSnapshot {
                stamp: runtime.stamp(),
                revision: 1,
                surfaces: vec![app],
                focused: Some(app.key),
            },
            &mut sink,
        )
        .unwrap();
    runtime
        .accept_surface_frame(SurfaceFrame {
            stamp: runtime.stamp(),
            snapshot_revision: 1,
            surface: app.key,
            revision: 1,
        })
        .unwrap();

    // Populate frame, held key, audio block, and clipboard item.
    runtime.media_video_mut().record_presented_frame(
        nightjar_desktop_media::workstation::video::PresentedSurfaceFrame {
            surface: app.key,
            revision: 1,
            width: 1280,
            height: 720,
            format: 0x0100,
            hdr: false,
            full_range: false,
            frame_number: 1,
            is_idr: true,
            payload: vec![0xFF; 64],
        },
    );
    runtime.media_audio_mut().set_playback_enabled(true);
    let now = Instant::now();
    runtime
        .media_audio_mut()
        .push_playback_block(&vec![9i16; WORK_PLAYBACK_BLOCK_SAMPLES], now, now)
        .unwrap();
    runtime.media_clipboard_mut().set_access(TEXT);
    let rev = runtime.media_clipboard().current_revision();
    runtime
        .media_clipboard_mut()
        .accept_remote_item(rev, Item::Text("secret".into()))
        .unwrap();
    let k_id = runtime.controller_mut().queue_key(0x04, true).unwrap();
    runtime.dispatch_input(k_id).unwrap();
    assert_eq!(runtime.controller().held_inputs().len(), 1);
    assert_eq!(runtime.media_video().presented_surface_count(), 1);
    assert_eq!(runtime.media_audio().queued_playback_blocks(), 1);
    assert!(runtime.media_clipboard().last_received().is_some());

    // Focus loss clears frames, releases held keys, and tears down audio & clipboard.
    let report = runtime.handle_focus_loss(&mut sink);
    assert_eq!(report.reason, TeardownReason::FocusLoss);
    assert_eq!(report.release.released.len(), 1);
    assert!(runtime.controller().held_inputs().is_empty());
    assert_eq!(runtime.media_video().presented_surface_count(), 0);
    assert_eq!(runtime.media_audio().queued_playback_blocks(), 0);
    assert!(!runtime.media_audio().playback_enabled());
    assert!(runtime.media_clipboard().last_received().is_none());

    // Re-engage, hold a key, and trigger Ctrl+Alt+Shift+R ReleaseInput shortcut.
    runtime.media_input_mut().engage();
    runtime
        .accept_surface_frame(SurfaceFrame {
            stamp: runtime.stamp(),
            snapshot_revision: 1,
            surface: app.key,
            revision: 2,
        })
        .unwrap();
    runtime.media_video_mut().record_presented_frame(
        nightjar_desktop_media::workstation::video::PresentedSurfaceFrame {
            surface: app.key,
            revision: 2,
            width: 1280,
            height: 720,
            format: 0x0100,
            hdr: false,
            full_range: false,
            frame_number: 2,
            is_idr: true,
            payload: vec![0xEE; 64],
        },
    );
    let k2 = runtime.controller_mut().queue_key(0x05, true).unwrap();
    runtime.dispatch_input(k2).unwrap();
    let mods = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;
    let rel_report = runtime
        .handle_sdl_key(SDL_SCANCODE_R, mods, true, false, &mut sink)
        .expect("ReleaseInput chord must trigger teardown");
    assert_eq!(rel_report.reason, TeardownReason::ReleaseInput);
    assert_eq!(rel_report.release.released.len(), 1);
    assert_eq!(runtime.media_video().presented_surface_count(), 0);

    // Revocation transitions phase to Blocked and destroys auxiliary windows.
    let rev_report = runtime.handle_revocation(LossReason::Revoked, &mut sink);
    assert_eq!(
        rev_report.reason,
        TeardownReason::Revoked(LossReason::Revoked)
    );
    assert!(rev_report.windows_destroyed);
    assert_eq!(runtime.phase(), Phase::Blocked);
    assert!(!runtime.is_active());
    assert_eq!(runtime.windows().surface_count(), 0);
}

#[test]
fn loopback_tls13_runtime_attaches_and_tears_down_immediately_on_server_disconnect() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();

    let (close_tx, close_rx) = std::sync::mpsc::channel::<()>();
    let server_token = ticket.attachment_token.clone();
    let server_gen = ticket.generation;
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &server_token, server_gen);
        assert!(transport.matches(&server_token, server_gen));

        // Accept initial RWBN kind 5 video bind sent by dial_and_attach (B1).
        let _ = accept_desktop(&mut transport, &server_token, server_gen, 0x50);

        // Accept one input bind request so the runtime dispatches a real key over TLS 1.3.
        let _ = transport.delivery(true).unwrap().expect("input bind");
        accept_input(&mut transport, &server_token, server_gen, [0x5A; 16])
            .expect("respond input bind");

        // Read one input record, then wait for close signal and close the socket.
        let _ = transport.delivery(true).unwrap().expect("input key record");
        let _ = close_rx.recv();
        transport.close();
    });

    let mut runtime =
        connect(ticket, &record, &client_id).expect("live loopback connect_from_ticket");
    assert!(runtime.is_active());
    assert!(runtime.has_live_channels());

    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut runtime, &mut sink);
    assert!(runtime.has_video_receiver());
    runtime.switch_presentation(PresentationMode::AppWindows);

    // Input route negotiates automatically via reconcile_channels after real RWVD presentation!
    let mut bound = runtime.has_input_route();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !bound {
        if let Ok(Some(ChannelEvent::Bound(route))) = runtime.poll_channels()
            && route.service() == Service::Input
        {
            bound = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(bound, "input route must bind over loopback TLS 1.3");

    let key_id = runtime.controller_mut().queue_key(0x04, true).unwrap();
    runtime.dispatch_input(key_id).unwrap();
    assert_eq!(runtime.controller().held_inputs().len(), 1);
    assert_eq!(runtime.media_video().presented_surface_count(), 1);

    // Trigger server disconnect and wait for server thread to close the socket.
    close_tx.send(()).unwrap();
    server_thread.join().unwrap();

    // Polling must observe disconnect and tear down frames, held keys, and windows immediately.
    let mut teardown = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Err(report) = runtime.poll_channels_or_teardown(&mut sink) {
            teardown = Some(report);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let report = teardown.expect("server disconnect must trigger immediate teardown");
    assert_eq!(report.reason, TeardownReason::ConnectionLost);
    assert!(report.frames_cleared);
    assert!(report.windows_destroyed);
    assert_eq!(runtime.media_video().presented_surface_count(), 0);
    assert!(runtime.controller().held_inputs().is_empty());
    assert!(!runtime.is_active());
    assert!(!runtime.has_live_channels());
    assert_eq!(runtime.phase(), Phase::Detached);
    assert_eq!(runtime.windows().surface_count(), 0);
}

#[test]
fn rwvd_header_parser_enforces_exact_32_byte_wire_contract() {
    let mut valid = Vec::new();
    valid.extend_from_slice(RWVD_MAGIC);
    valid.push(RWVD_VERSION);
    valid.extend_from_slice(&[0u8; 3]);
    valid.extend_from_slice(&11u64.to_le_bytes());
    valid.extend_from_slice(&42u64.to_le_bytes());
    valid.extend_from_slice(&3u64.to_le_bytes());
    valid.extend_from_slice(&[0xAA, 0xBB, 0xCC]);

    let parsed = parse_rwvd_record(&valid, 11).expect("valid RWVD header");
    assert_eq!(parsed.generation, 11);
    assert_eq!(parsed.window, 42);
    assert_eq!(parsed.incarnation, 3);
    assert_eq!(parsed.payload, &[0xAA, 0xBB, 0xCC]);

    // Mismatched generation rejected.
    assert!(parse_rwvd_record(&valid, 12).is_none());
    assert!(parse_rwvd_record(&valid, 0).is_none());

    // Wrong magic rejected.
    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(parse_rwvd_record(&bad_magic, 11).is_none());

    // Wrong version rejected.
    let mut bad_ver = valid.clone();
    bad_ver[4] = 2;
    assert!(parse_rwvd_record(&bad_ver, 11).is_none());

    // Nonzero reserved byte rejected.
    let mut bad_res = valid.clone();
    bad_res[6] = 1;
    assert!(parse_rwvd_record(&bad_res, 11).is_none());

    // Zero window or incarnation rejected.
    let mut zero_win = valid.clone();
    zero_win[16..24].copy_from_slice(&0u64.to_le_bytes());
    assert!(parse_rwvd_record(&zero_win, 11).is_none());
    let mut zero_inc = valid.clone();
    zero_inc[24..32].copy_from_slice(&0u64.to_le_bytes());
    assert!(parse_rwvd_record(&zero_inc, 11).is_none());

    // Empty payload rejected.
    assert!(parse_rwvd_record(&valid[..RWVD_HEADER_LEN], 11).is_none());
}

#[test]
fn runtime_wheel_dispatches_without_held_keys_and_drops_when_released() {
    let id = test_client_identity();
    let record = test_record(id.certificate_pem());
    let ticket = test_ticket();
    let mut runtime =
        WorkSessionRuntime::open_from_ticket(1, ticket, &record, &id, FakeWindowBackend::default())
            .unwrap();
    let mut sink = crate::workstation::present::SdlWorkVideoSink::new();
    let app = sample_surface(10, SurfaceKind::Application, None);
    runtime.switch_presentation(PresentationMode::AppWindows);
    runtime
        .reconcile_snapshot(
            SurfaceSnapshot {
                stamp: runtime.stamp(),
                revision: 1,
                surfaces: vec![app],
                focused: Some(app.key),
            },
            &mut sink,
        )
        .unwrap();
    runtime
        .accept_surface_frame(SurfaceFrame {
            stamp: runtime.stamp(),
            snapshot_revision: 1,
            surface: app.key,
            revision: 1,
        })
        .unwrap();

    let steps = runtime.handle_sdl_wheel(app.key, 640.0, 360.0, 0.0, -2.0, false);
    assert_eq!(steps, 1);
    assert!(
        runtime.controller().held_inputs().is_empty(),
        "native wheel events must never leave keys held"
    );

    // After Ctrl+Alt+Shift+R release, wheel events are suppressed.
    let _ = runtime.handle_release_input(&mut sink);
    assert_eq!(
        runtime.handle_sdl_wheel(app.key, 640.0, 360.0, 0.0, 1.0, false),
        0
    );
}

#[test]
fn loopback_webauthn_negotiation_explicit_approval_cancel_and_revocation_abort() {
    use crate::workstation::webauthn::{
        AuthenticatorRequest, BackendOutcome, CTAP2_CMD_GET_ASSERTION, CancelHandle, CborValue,
        WorkWebAuthnBackend, encode_cbor, encode_ctap2_get_assertion_response,
    };
    use nightjar_core::work_webauthn::{CancelReason, Record};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    struct ScriptedBackend {
        invocations: Arc<AtomicUsize>,
        cancel_seen: Arc<AtomicBool>,
        outcomes: Arc<Mutex<Vec<Option<BackendOutcome>>>>,
        late_rx: Arc<Mutex<Option<std::sync::mpsc::Receiver<BackendOutcome>>>>,
    }
    impl WorkWebAuthnBackend for ScriptedBackend {
        fn api_version(&self) -> u32 {
            7
        }
        fn execute(&self, _req: AuthenticatorRequest, cancel: CancelHandle) -> BackendOutcome {
            let flag = Arc::clone(&self.cancel_seen);
            cancel.set_hook(move || {
                flag.store(true, Ordering::SeqCst);
            });
            // Counted after the hook, so a test that waits for the count can cancel it.
            self.invocations.fetch_add(1, Ordering::SeqCst);
            let next = self.outcomes.lock().unwrap().remove(0);
            if let Some(outcome) = next {
                return outcome;
            }
            let rx = self.late_rx.lock().unwrap().take().unwrap();
            loop {
                if cancel.is_cancelled() {
                    return BackendOutcome::Cancelled(
                        cancel.reason().unwrap_or(CancelReason::UserCancelled),
                    );
                }
                match rx.recv_timeout(Duration::from_millis(5)) {
                    Ok(o) => return o,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => return BackendOutcome::Cancelled(CancelReason::Disconnected),
                }
            }
        }
    }

    let mut ctap2_req = vec![CTAP2_CMD_GET_ASSERTION];
    encode_cbor(
        &CborValue::Map(vec![
            (CborValue::Unsigned(1), CborValue::Text("github.com".into())),
            (CborValue::Unsigned(2), CborValue::Bytes(vec![0x42; 32])),
        ]),
        &mut ctap2_req,
    );
    let ctap2_resp = encode_ctap2_get_assertion_response(&[1, 2, 3], &[0xAA; 37], &[0xBB; 64], &[]);

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let cid1 = [0xA1; 16];
    let cid2 = [0xA2; 16];
    let cid3 = [0xA3; 16];
    let ctap2_req_srv = ctap2_req.clone();
    let ctap2_resp_srv = ctap2_resp.clone();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);

        // 0. Accept initial RWBN kind 5 video bind from dial_and_attach (B1).
        let _ = accept_desktop(&mut transport, &token, generation, 0x54);

        // 1. Accept Service::Input (auto-requested on presentation) + Service::WebAuthn (RWBN kind 10).
        let mut wa_channel = None;
        while wa_channel.is_none() {
            let bind_bytes = transport.receive().expect("service bind");
            assert!(bind_bytes.starts_with(b"RWBN"));
            let kind = bind_bytes.get(5).copied();
            transport
                .respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, raw)?;
                    if kind == Some(10) {
                        let (ch, reply) = verified.webauthn([0x55; 16])?;
                        wa_channel = Some(ch);
                        send_reply(send, &reply)?;
                    } else {
                        let (_in_ch, reply) = verified.input([0x56; 16])?;
                        send_reply(send, &reply)?;
                    }
                    Ok(())
                })
                .expect("respond bind");
        }
        let mut ch = wa_channel.expect("channel");

        // 2. Send Version -> expect Version(7) immediately.
        let ver_wire = ch.seal(&Record::version(3).unwrap()).unwrap();
        transport.send(&ver_wire).unwrap();
        let ver_bytes = transport.receive().expect("version reply");
        assert!(ver_bytes.starts_with(b"RWWA"));
        assert_eq!(ch.open(&ver_bytes).unwrap(), Record::version(7).unwrap());

        // 3. Send Request 1 -> expect signed Response after explicit user approval.
        let req1_wire = ch
            .seal(&Record::request(cid1, "github.com", 30_000, &ctap2_req_srv).unwrap())
            .unwrap();
        transport.send(&req1_wire).unwrap();
        let resp1_bytes = transport.receive().expect("response 1");
        assert!(resp1_bytes.starts_with(b"RWWA"));
        assert_eq!(
            ch.open(&resp1_bytes).unwrap(),
            Record::response(cid1, 0, &ctap2_resp_srv).unwrap()
        );

        // 4. Send Request 2 -> expect UserCancelled on explicit Cancel.
        let req2_wire = ch
            .seal(&Record::request(cid2, "github.com", 30_000, &ctap2_req_srv).unwrap())
            .unwrap();
        transport.send(&req2_wire).unwrap();
        let cancel2_bytes = transport.receive().expect("cancel 2");
        assert!(cancel2_bytes.starts_with(b"RWWA"));
        assert_eq!(
            ch.open(&cancel2_bytes).unwrap(),
            Record::cancel(cid2, CancelReason::UserCancelled).unwrap()
        );

        // 5. Send Request 3 -> mid-ceremony revoke expects GrantRevoked + RWST(WebAuthn).
        let req3_wire = ch
            .seal(&Record::request(cid3, "github.com", 30_000, &ctap2_req_srv).unwrap())
            .unwrap();
        transport.send(&req3_wire).unwrap();
        let cancel3_bytes = transport.receive().expect("cancel 3");
        assert!(cancel3_bytes.starts_with(b"RWWA"));
        assert_eq!(
            ch.open(&cancel3_bytes).unwrap(),
            Record::cancel(cid3, CancelReason::GrantRevoked).unwrap()
        );
        let stopped = transport.receive().expect("stop webauthn");
        assert!(stopped.starts_with(b"RWST") && stopped.get(5) == Some(&10));
        transport.close();
    });

    let mut runtime = connect(ticket, &record, &client_id).unwrap();
    let invocations = Arc::new(AtomicUsize::new(0));
    let cancel_seen = Arc::new(AtomicBool::new(false));
    let (late_tx, late_rx) = std::sync::mpsc::channel();
    runtime.set_webauthn_backend(Arc::new(ScriptedBackend {
        invocations: Arc::clone(&invocations),
        cancel_seen: Arc::clone(&cancel_seen),
        outcomes: Arc::new(Mutex::new(vec![
            Some(BackendOutcome::Signed(ctap2_resp.clone())),
            None,
        ])),
        late_rx: Arc::new(Mutex::new(Some(late_rx))),
    }));

    // Present first frame via real RWVD so owner consent is live.
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut runtime, &mut sink);
    runtime.switch_presentation(PresentationMode::AppWindows);

    // Denied until both grant AND host capability are active.
    assert_eq!(runtime.begin_webauthn(), Err(WebAuthnError::Denied));
    runtime.sync_webauthn_policy(true, false);
    assert_eq!(runtime.begin_webauthn(), Err(WebAuthnError::Denied));

    // Enabling both negotiates Service::WebAuthn.
    runtime.sync_webauthn_policy(true, true);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !runtime.has_webauthn_route() {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.has_webauthn_route());

    // Drain Version + Request 1 -> banner appears without auto-approving.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !matches!(runtime.webauthn_state(), CeremonyState::AwaitingApproval(_))
    {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        runtime.webauthn_state(),
        CeremonyState::AwaitingApproval(p) if p.ceremony_id == cid1 && p.rp_id == "github.com"
    ));
    assert_eq!(
        invocations.load(Ordering::SeqCst),
        0,
        "no silent background signing"
    );

    // Explicit approve -> signed response sent.
    assert!(runtime.handle_webauthn_approve(cid1));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && runtime.webauthn_state() != &CeremonyState::Idle {
        let _ = runtime.poll_webauthn();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(runtime.webauthn_state(), &CeremonyState::Idle);
    assert_eq!(invocations.load(Ordering::SeqCst), 1);

    // Request 2 -> explicit cancel.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !matches!(runtime.webauthn_state(), CeremonyState::AwaitingApproval(_))
    {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.handle_webauthn_cancel(cid2));
    assert_eq!(runtime.webauthn_state(), &CeremonyState::Idle);
    assert_eq!(invocations.load(Ordering::SeqCst), 1);

    // Request 3 -> approve -> revoke grant mid-ceremony -> immediate abort + late response dropped.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !matches!(runtime.webauthn_state(), CeremonyState::AwaitingApproval(_))
    {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.handle_webauthn_approve(cid3));
    let entered_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < entered_deadline && invocations.load(Ordering::SeqCst) < 2 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(invocations.load(Ordering::SeqCst), 2);
    runtime.sync_webauthn_policy(false, true);
    assert_eq!(runtime.webauthn_state(), &CeremonyState::Idle);
    let _ = late_tx.send(BackendOutcome::Signed(ctap2_resp));
    std::thread::sleep(Duration::from_millis(20));
    assert!(cancel_seen.load(Ordering::SeqCst));
    assert!(!runtime.poll_webauthn());

    server_thread.join().unwrap();
}

#[test]
fn webauthn_handoff_and_focus_loss_abort_ceremony_immediately() {
    use crate::workstation::webauthn::{
        AuthenticatorRequest, BackendOutcome, CTAP2_CMD_GET_ASSERTION, CancelHandle, CborValue,
        WorkWebAuthnBackend, encode_cbor,
    };
    use nightjar_core::work_webauthn::{CancelReason, Record};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    struct HoldingBackend {
        entered: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
    }
    impl WorkWebAuthnBackend for HoldingBackend {
        fn api_version(&self) -> u32 {
            7
        }
        fn execute(&self, _req: AuthenticatorRequest, cancel: CancelHandle) -> BackendOutcome {
            let flag = Arc::clone(&self.cancelled);
            cancel.set_hook(move || flag.store(true, Ordering::SeqCst));
            self.entered.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if cancel.is_cancelled() {
                    return BackendOutcome::Cancelled(
                        cancel.reason().unwrap_or(CancelReason::Disconnected),
                    );
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            BackendOutcome::Error(0x8009_0036)
        }
    }

    let mut ctap2_req = vec![CTAP2_CMD_GET_ASSERTION];
    encode_cbor(
        &CborValue::Map(vec![
            (
                CborValue::Unsigned(1),
                CborValue::Text("sso.corp.test".into()),
            ),
            (CborValue::Unsigned(2), CborValue::Bytes(vec![0x19; 32])),
        ]),
        &mut ctap2_req,
    );

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let cid1 = [0xB1; 16];
    let cid2 = [0xB2; 16];
    let req_bytes = ctap2_req.clone();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x65);
        let mut ch = None;
        while ch.is_none() {
            let raw_bind = transport.receive().expect("bind");
            let kind = raw_bind.get(5).copied();
            transport
                .respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, raw)?;
                    if kind == Some(10) {
                        let (wa, reply) = verified.webauthn([0x66; 16])?;
                        ch = Some(wa);
                        send_reply(send, &reply)?;
                    } else {
                        let (_in_ch, reply) = verified.input([0x67; 16])?;
                        send_reply(send, &reply)?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        let mut ch = ch.unwrap();

        // Request 1 aborted by focus loss -> expects UserCancelled (skip RWST input stop).
        let wire1 = ch
            .seal(&Record::request(cid1, "sso.corp.test", 30_000, &req_bytes).unwrap())
            .unwrap();
        transport.send(&wire1).unwrap();
        let cancel1_bytes = loop {
            let raw = transport.receive().expect("focus-loss cancel");
            if raw.starts_with(b"RWST") {
                continue;
            }
            break raw;
        };
        assert!(cancel1_bytes.starts_with(b"RWWA"));
        assert_eq!(
            ch.open(&cancel1_bytes).unwrap(),
            Record::cancel(cid1, CancelReason::UserCancelled).unwrap()
        );

        // Request 2 aborted by handoff -> expects Disconnected (skip any RWBN/RWST input bind from refocus).
        let wire2 = ch
            .seal(&Record::request(cid2, "sso.corp.test", 30_000, &req_bytes).unwrap())
            .unwrap();
        transport.send(&wire2).unwrap();
        let cancel2_bytes = loop {
            let raw = transport.receive().expect("handoff cancel");
            if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
                continue;
            }
            if raw.starts_with(b"RWST") {
                continue;
            }
            break raw;
        };
        assert!(cancel2_bytes.starts_with(b"RWWA"));
        assert_eq!(
            ch.open(&cancel2_bytes).unwrap(),
            Record::cancel(cid2, CancelReason::Disconnected).unwrap()
        );
        transport.close();
    });

    let mut runtime = connect(ticket, &record, &client_id).unwrap();
    let entered_flag = Arc::new(AtomicBool::new(false));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    runtime.set_webauthn_backend(Arc::new(HoldingBackend {
        entered: Arc::clone(&entered_flag),
        cancelled: Arc::clone(&cancel_flag),
    }));

    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut runtime, &mut sink);
    let app = sample_surface(10, SurfaceKind::Application, None);
    runtime.switch_presentation(PresentationMode::AppWindows);
    runtime.sync_webauthn_policy(true, true);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !runtime.has_webauthn_route() {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }

    // Wait for Request 1, approve, then trigger focus loss.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !matches!(runtime.webauthn_state(), CeremonyState::AwaitingApproval(_))
    {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.handle_webauthn_approve(cid1));
    let entered_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < entered_deadline && !entered_flag.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(entered_flag.load(Ordering::SeqCst));
    let _ = runtime.handle_focus_loss(&mut sink);
    assert_eq!(runtime.webauthn_state(), &CeremonyState::Idle);
    std::thread::sleep(Duration::from_millis(20));
    assert!(cancel_flag.load(Ordering::SeqCst));

    // Regain focus, wait for Request 2, approve, then trigger handoff.
    entered_flag.store(false, Ordering::SeqCst);
    cancel_flag.store(false, Ordering::SeqCst);
    runtime.handle_window_focus(app.key);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !matches!(runtime.webauthn_state(), CeremonyState::AwaitingApproval(_))
    {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.handle_webauthn_approve(cid2));
    let entered_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < entered_deadline && !entered_flag.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(entered_flag.load(Ordering::SeqCst));
    let _ = runtime.handle_handoff(&mut sink);
    assert_eq!(runtime.webauthn_state(), &CeremonyState::Idle);
    std::thread::sleep(Duration::from_millis(20));
    assert!(cancel_flag.load(Ordering::SeqCst));

    server_thread.join().unwrap();
}

#[test]
fn loopback_wheel_pen_capability_gating_and_focus_loss_pen_lift() {
    use nightjar_core::work_input::{
        PEN_BUTTON_TIP, PEN_FLAG_IN_RANGE, PEN_MAX_PRESSURE, PEN_MAX_TILT,
    };
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);

        // Accept initial RWBN kind 5 video bind from dial_and_attach (B1).
        let _ = accept_desktop(&mut transport, &token, generation, 0x30);

        // Bind Service::Input for app window 10.
        let bind_raw = transport.receive().expect("input bind");
        assert!(bind_raw.starts_with(b"RWBN"));
        let mut input_ch = None;
        transport
            .respond(|srv, raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, raw)?;
                let (ch, reply) = verified.input([0x31; 16])?;
                input_ch = Some(ch);
                send_reply(send, &reply)
            })
            .expect("accept input");
        let mut ch = input_ch.unwrap();

        // 1. Native wheel record (RWIP kind 7) with both dx and dy ticks.
        let wheel_raw = transport.receive().expect("wheel record");
        assert!(wheel_raw.starts_with(b"RWIP"));
        assert!(
            ch.open(&wheel_raw).unwrap().1
                == WireInputEvent::Wheel {
                    x: 640,
                    y: 360,
                    dx: 120,
                    dy: -240,
                }
        );

        // 2. Native pen down record (RWIP kind 8).
        let pen_down_raw = transport.receive().expect("pen down");
        assert!(
            ch.open(&pen_down_raw).unwrap().1
                == WireInputEvent::Pen {
                    x: 400,
                    y: 300,
                    pressure: PEN_MAX_PRESSURE / 2,
                    tilt_x: 0,
                    tilt_y: 0,
                    buttons: PEN_BUTTON_TIP,
                    flags: PEN_FLAG_IN_RANGE,
                }
        );

        // 3. Pen pressure + tilt axis record.
        let pen_axis_raw = transport.receive().expect("pen axis");
        assert!(
            ch.open(&pen_axis_raw).unwrap().1
                == WireInputEvent::Pen {
                    x: 410,
                    y: 310,
                    pressure: PEN_MAX_PRESSURE,
                    tilt_x: 0,
                    tilt_y: 0,
                    buttons: PEN_BUTTON_TIP,
                    flags: PEN_FLAG_IN_RANGE,
                }
        );
        let pen_tilt_raw = transport.receive().expect("pen tilt");
        assert!(
            ch.open(&pen_tilt_raw).unwrap().1
                == WireInputEvent::Pen {
                    x: 410,
                    y: 310,
                    pressure: PEN_MAX_PRESSURE,
                    tilt_x: PEN_MAX_TILT,
                    tilt_y: 0,
                    buttons: PEN_BUTTON_TIP,
                    flags: PEN_FLAG_IN_RANGE,
                }
        );

        // 4. Focus loss must emit clean zero-pressure pen-lift before stopping.
        let lift_raw = transport.receive().expect("pen lift");
        assert!(
            ch.open(&lift_raw).unwrap().1
                == WireInputEvent::Pen {
                    x: 410,
                    y: 310,
                    pressure: 0,
                    tilt_x: 0,
                    tilt_y: 0,
                    buttons: 0,
                    flags: 0,
                }
        );
        transport.close();
    });

    let mut runtime = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut runtime, &mut sink);
    let app = sample_surface(10, SurfaceKind::Application, None);
    runtime.switch_presentation(PresentationMode::AppWindows);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !runtime.has_input_route() {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.has_input_route());

    // Capabilities default to false: wheel & pen are denied cleanly WITHOUT retiring input!
    assert_eq!(
        runtime.handle_sdl_wheel(app.key, 640.0, 360.0, 1.0, -2.0, false),
        0
    );
    assert!(
        runtime.has_input_route(),
        "denied wheel must never retire the input channel"
    );
    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `ptouch` fields is sound.
    let mut pen_down: SDL_Event = unsafe { std::mem::zeroed() };
    pen_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
    pen_down.ptouch.windowID = SDL_WindowID(1);
    pen_down.ptouch.which = SDL_PenID(7);
    pen_down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
    pen_down.ptouch.x = 400.0;
    pen_down.ptouch.y = 300.0;
    pen_down.ptouch.down = true;
    assert!(!runtime.handle_sdl_pen(app.key, &pen_down));
    assert!(
        runtime.has_input_route(),
        "denied pen must never retire the input channel"
    );

    // Advertise wheel_input + pen_input + grant Tablet -> native wheel + pen flow live!
    runtime.set_capabilities(WorkstationCapabilities {
        wheel_input: true,
        pen_input: true,
        ..Default::default()
    });
    runtime.sync_peripheral_grants(false, false, true);

    assert_eq!(
        runtime.handle_sdl_wheel(app.key, 640.0, 360.0, 1.0, -2.0, false),
        1
    );
    assert!(runtime.handle_sdl_pen(app.key, &pen_down));

    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `paxis` fields is sound.
    let mut pen_pressure: SDL_Event = unsafe { std::mem::zeroed() };
    pen_pressure.paxis.r#type = SDL_EVENT_PEN_AXIS;
    pen_pressure.paxis.windowID = SDL_WindowID(1);
    pen_pressure.paxis.which = SDL_PenID(7);
    pen_pressure.paxis.pen_state = SDL_PEN_INPUT_DOWN;
    pen_pressure.paxis.x = 410.0;
    pen_pressure.paxis.y = 310.0;
    pen_pressure.paxis.axis = SDL_PEN_AXIS_PRESSURE;
    pen_pressure.paxis.value = 1.0;
    assert!(runtime.handle_sdl_pen(app.key, &pen_pressure));

    let mut pen_tilt = pen_pressure;
    pen_tilt.paxis.axis = SDL_PEN_AXIS_XTILT;
    pen_tilt.paxis.value = 90.0;
    assert!(runtime.handle_sdl_pen(app.key, &pen_tilt));

    // Focus loss sends clean zero-pressure pen lift over TLS!
    let _ = runtime.handle_focus_loss(&mut sink);
    assert!(!runtime.media_input().has_active_pen());

    server_thread.join().unwrap();
}

#[test]
fn loopback_multi_window_a_to_b_focus_switch_rebinds_input() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);

        // 0. Accept initial RWBN kind 5 video bind with two app windows (101 & 102).
        let _ = server_accept_video_bind(
            &mut transport,
            &token,
            generation,
            [0x40; 16],
            &[
                sample_video_track(101, 1280, 720),
                sample_video_track(102, 1280, 720),
            ],
        );

        // 1. Bind input for window A.
        let raw_a = transport.receive().expect("bind A");
        assert!(raw_a.starts_with(b"RWBN"));
        accept_input(&mut transport, &token, generation, [0x41; 16]).expect("reply A");

        // 2. Expect RWST stopping window A input, then fresh RWBN binding window B!
        let stop_a = transport.receive().expect("stop A");
        assert!(stop_a.starts_with(b"RWST"));
        let raw_b = transport.receive().expect("bind B");
        assert!(raw_b.starts_with(b"RWBN"));
        accept_input(&mut transport, &token, generation, [0x42; 16]).expect("reply B");
        transport.close();
    });

    let mut runtime = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut runtime, &mut sink);
    let app_a = sample_surface(101, SurfaceKind::Application, None);
    let app_b = sample_surface(102, SurfaceKind::Application, None);
    runtime.switch_presentation(PresentationMode::AppWindows);
    assert_eq!(runtime.windows().surface_count(), 2);
    // The second one opens with its first picture.
    assert!(
        runtime
            .windows
            .upload_decoded_frame(app_b.key, &picture(app_b.key))
    );

    // Multi-track video install does not guess focus for 2+ windows; the
    // platform's focus gesture selects window A first.
    runtime.handle_window_focus(app_a.key);
    poll_while(&mut runtime, &mut sink, |rt| rt.input_surface().is_none());
    assert_eq!(runtime.input_surface(), Some(app_a.key));

    // Switch focus A -> B: retires A's input route and binds B's live input route!
    runtime.handle_window_focus(app_b.key);
    poll_while(&mut runtime, &mut sink, |rt| {
        rt.input_surface() != Some(app_b.key)
    });
    assert_eq!(runtime.input_surface(), Some(app_b.key));

    server_thread.join().unwrap();
}

fn window_key(window: u64, list: u64) -> SurfaceKey {
    SurfaceKey::new(WindowId::new(window), Incarnation::new(list))
}

/// These windows as the PC's `list`th list has them.
fn tracks_of(windows: &[u64], list: u64) -> Vec<Track> {
    windows
        .iter()
        .map(|&window| Track {
            incarnation: list,
            ..sample_video_track(window, 1280, 720)
        })
        .collect()
}

fn had_a_picture(rt: &WorkSessionRuntime<FakeWindowBackend>, surface: SurfaceKey) -> bool {
    rt.windows()
        .descriptor(surface)
        .is_some_and(|window| window.presented_revision.is_some())
}

/// The window here gets a picture of the window as the newest list has it.
#[track_caller]
fn draw(rt: &mut WorkSessionRuntime<FakeWindowBackend>, surface: SurfaceKey) {
    let mut frame = picture(surface);
    let bounds = rt.windows().descriptor(surface).unwrap().bounds;
    (frame.window.width, frame.window.height) = (bounds.width, bounds.height);
    assert!(rt.windows.upload_decoded_frame(surface, &frame));
}

/// A tenth of a second in which the app could ask for something. On a slow PC a nap of 5 ms can take
/// many times as long.
fn poll_a_while(rt: &mut WorkSessionRuntime<FakeWindowBackend>, sink: &mut NoopVideoSink) {
    let over = Instant::now() + Duration::from_millis(100);
    while Instant::now() < over {
        let _ = rt.poll_channels_or_teardown(sink);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn is_input_bind(raw: &[u8]) -> bool {
    raw.starts_with(b"RWBN") && raw.get(5) == Some(&4)
}

/// Waits until Nightjar asks for a keyboard, answers, and says for which window that was.
fn answer_input_bind(
    transport: &mut ServerTransport,
    token: &str,
    generation: u64,
    route: Option<[u8; 16]>,
) -> SurfaceKey {
    let raw = transport.receive().unwrap();
    assert!(is_input_bind(&raw), "asked for {:?}", raw.get(5));
    let _ = transport.respond(|srv, raw, send| -> Result<(), WireError> {
        let bind = srv.receive(token, generation, raw)?;
        let (_, reply) = bind.input(route.ok_or(WireError::Denied)?)?;
        send_reply(send, &reply)
    });
    let number = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().unwrap());
    window_key(number(40), number(48))
}

/// The PC refuses while a program is busy or the window just comes to its front. With 8.1.0 and
/// older that ends the window's picture too, and it comes back with the next list.
#[test]
fn a_keyboard_refused_once_comes_by_itself() {
    for picture_ends in [false, true] {
        let (server, ticket, record, client_id) = loopback_pc();
        let token = ticket.attachment_token.clone();
        let generation = ticket.generation;
        let lists = 1 + u64::from(picture_ends);
        let host = std::thread::spawn(move || {
            let mut transport = accept(server, &token, generation);
            for list in 1..=lists {
                let id = [0xb0 + list as u8; 16];
                let tracks = tracks_of(&[10, 20], list);
                server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
                if list == 1 {
                    let asked = answer_input_bind(&mut transport, &token, generation, None);
                    assert_eq!(asked, window_key(20, 1));
                }
            }
            let id = Some([0xb5; 16]);
            let asked = answer_input_bind(&mut transport, &token, generation, id);
            assert_eq!(asked, window_key(20, lists));
            assert!(!transport.receive().unwrap().starts_with(b"RWBN"), "a key");
            while transport.receive().is_ok() {}
        });

        let mut rt = connect(ticket, &record, &client_id).unwrap();
        let mut sink = NoopVideoSink::default();
        drain_video_bind(&mut rt, &mut sink);
        let window = window_key(20, 1);
        assert!(rt.windows.upload_decoded_frame(window, &picture(window)));
        rt.handle_window_focus(window);
        poll_while(&mut rt, &mut sink, |rt| rt.input_blocked_surface.is_none());
        assert_eq!(rt.input_surface(), None, "refused");
        if picture_ends {
            // The one more try is due before the next list.
            assert!(rt.layout_renewal.ask(Instant::now()));
            rt.note_ended_window(window, Instant::now());
        }
        poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
        assert_eq!(rt.input_surface(), Some(window_key(20, lists)), "no click");
        let _ = rt.handle_sdl_key(SDL_SCANCODE_A, SDL_KMOD_NONE, true, false, &mut sink);
        assert_eq!(rt.controller().held_inputs().len(), 1);
        drop(rt);
        host.join().unwrap();
    }
}

/// A program opens another window. The PC has it in front already, so nobody may ask for the
/// keyboard of the one before: the PC would bring that one to its front, and a window that closes
/// when it loses the focus would be gone before it shows here.
#[test]
fn nobody_asks_for_the_window_before_while_a_new_one_opens() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        for (list, windows) in [(1, &[10, 20][..]), (2, &[10, 20, 30])] {
            let id = [0xc0 + list as u8; 16];
            let tracks = tracks_of(windows, list);
            server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
            let id = Some([0xc5 + list as u8; 16]);
            let asked = answer_input_bind(&mut transport, &token, generation, id);
            assert_eq!(asked, window_key(10 + 10 * list, list));
            if list == 1 {
                assert!(transport.receive().unwrap().starts_with(b"RWST"));
            }
        }
        while transport.receive().is_ok() {}
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    let window = window_key(20, 1);
    assert!(rt.windows.upload_decoded_frame(window, &picture(window)));
    rt.handle_window_focus(window);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert_eq!(rt.input_surface(), Some(window));

    rt.request_video_renegotiation();
    let new = window_key(30, 2);
    poll_while(&mut rt, &mut sink, |rt| !had_a_picture(rt, new));
    poll_a_while(&mut rt, &mut sink);
    assert!(rt.windows().waits_for_a_new_window());
    assert!(rt.windows.upload_decoded_frame(new, &picture(new)));
    // It is open, and the system needs a moment to give it the focus.
    poll_a_while(&mut rt, &mut sink);
    assert!(!rt.windows().waits_for_a_new_window());
    assert_eq!(rt.input_surface(), None);
    rt.handle_window_focus(new);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert_eq!(rt.input_surface(), Some(new));
    drop(rt);
    host.join().unwrap();
}

/// Every refusal can end the pictures too. With each list after it the window asked again.
#[test]
fn a_keyboard_refused_twice_waits_for_a_click_through_the_next_lists() {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let clicked = std::sync::Arc::new(AtomicBool::new(false));
    let refused = std::sync::Arc::new(AtomicU32::new(0));
    let (there, refuses) = (clicked.clone(), refused.clone());
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        for list in 1..=4 {
            let id = [0x60 + list as u8; 16];
            let tracks = tracks_of(&[10, 20], list);
            server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
            if list <= 2 {
                answer_input_bind(&mut transport, &token, generation, None);
                refuses.fetch_add(1, SeqCst);
            }
        }
        assert!(is_input_bind(&transport.receive().unwrap()));
        assert!(there.load(SeqCst), "asked without a click");
        accept_input(&mut transport, &token, generation, [0x65; 16]).unwrap();
        while transport.receive().is_ok() {}
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    let window = window_key(20, 1);
    draw(&mut rt, window);
    rt.handle_window_focus(window);
    poll_while(&mut rt, &mut sink, |rt| rt.input_blocked_surface.is_none());
    assert_eq!(rt.input_blocked_surface, Some(window), "refused");
    for list in 2..=4 {
        let window = window_key(20, list);
        rt.request_video_renegotiation();
        poll_while(&mut rt, &mut sink, |rt| {
            !had_a_picture(rt, window)
                || refused.load(SeqCst) < 2
                || rt.input_blocked_surface != Some(window)
        });
        poll_a_while(&mut rt, &mut sink);
        assert!(had_a_picture(&rt, window));
        assert_eq!(rt.input_blocked_surface, Some(window));
        let _ = rt.handle_sdl_key(SDL_SCANCODE_A, SDL_KMOD_NONE, true, false, &mut sink);
        let told = rt.lost_input(Instant::now());
        assert_eq!(told, Some(LostInput::UntilClick));
        assert_eq!(rt.controller().focused(), Some(window), "still in use");
        assert_eq!(rt.input_surface(), None);
    }

    clicked.store(true, SeqCst);
    rt.handle_sdl_pointer(window_key(20, 4), 10.0, 10.0, PointerAction::Down(1));
    poll_while(&mut rt, &mut sink, |rt| rt.input_surface().is_none());
    assert_eq!(rt.input_surface(), Some(window_key(20, 4)));
    drop(rt);
    host.join().unwrap();
}

/// The PC stops the keyboard of a window whose picture ends, as when a dialog opens over it. It says
/// first that the picture ended. Beside another window Nightjar then asks for the next list at once,
/// and the PC's stop comes too late.
#[test]
fn a_keyboard_that_stopped_with_its_picture_goes_on_with_it_but_not_beside_a_new_window() {
    use std::sync::atomic::Ordering::SeqCst;

    for asked_first in [false, true] {
        let (server, ticket, record, client_id) = loopback_pc();
        let token = ticket.attachment_token.clone();
        let generation = ticket.generation;
        let asked = std::sync::Arc::new(AtomicBool::new(!asked_first));
        let there = asked.clone();
        let host = std::thread::spawn(move || {
            let mut transport = accept(server, &token, generation);
            let bind = |transport: &mut ServerTransport, id| {
                assert!(is_input_bind(&transport.receive().unwrap()));
                let mut keys = None;
                transport
                    .respond(|srv, raw, send| -> Result<(), WireError> {
                        let (channel, reply) = srv.receive(&token, generation, raw)?.input(id)?;
                        keys = Some(channel);
                        send_reply(send, &reply)
                    })
                    .unwrap();
                keys.unwrap()
            };
            let show = |transport: &mut ServerTransport, list, windows: &[u64]| {
                let id = [0x70 + list as u8; 16];
                let tracks = tracks_of(windows, list);
                server_accept_video_bind(transport, &token, generation, id, &tracks);
            };
            show(&mut transport, 1, &[10, 20]);
            let _ = bind(&mut transport, [0x75; 16]);
            let route = transport.route(Service::Input).cloned().unwrap();
            while !there.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            transport.stop(&route).unwrap();
            if asked_first {
                assert!(transport.receive().unwrap().starts_with(b"RWST"));
            }
            // The dialog, and the list without it. Nobody may ask for the keyboard in between.
            show(&mut transport, 2, &[10, 20, 30]);
            show(&mut transport, 3, &[10, 20]);
            let mut keys = bind(&mut transport, [0x76; 16]);
            assert!(keys.open(&transport.receive().unwrap()).is_ok(), "a key");
            while transport.receive().is_ok() {}
        });

        let mut rt = connect(ticket, &record, &client_id).unwrap();
        let mut sink = NoopVideoSink::default();
        drain_video_bind(&mut rt, &mut sink);
        let window = window_key(20, 1);
        // The second one opens with its picture, and this sink draws none.
        assert!(rt.windows.upload_decoded_frame(window, &picture(window)));
        poll_a_while(&mut rt, &mut sink);
        assert!(!rt.windows().waits_for_a_new_window());
        rt.handle_window_focus(window);
        poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
        assert!(rt.has_input_route());
        if asked_first {
            rt.note_ended_window(window, Instant::now());
            poll_while(&mut rt, &mut sink, |rt| !rt.pending_video_negotiation());
            assert!(rt.pending_video_negotiation() && !rt.has_input_route());
            asked.store(true, SeqCst);
        } else {
            poll_while(&mut rt, &mut sink, |rt| rt.has_input_route());
            assert!(!rt.has_input_route() && rt.input_blocked_surface == Some(window));
            rt.request_video_renegotiation();
        }

        let dialog = window_key(30, 2);
        poll_while(&mut rt, &mut sink, |rt| !had_a_picture(rt, dialog));
        poll_a_while(&mut rt, &mut sink);
        assert!(rt.windows().waits_for_a_new_window());
        assert_eq!(rt.input_surface(), None);

        // The dialog is closed before it showed: the window behind it never lost the focus here.
        rt.request_video_renegotiation();
        let window = window_key(20, 3);
        poll_while(&mut rt, &mut sink, |rt| {
            rt.input_surface() != Some(window) || !had_a_picture(rt, window)
        });
        assert_eq!(rt.input_surface(), Some(window), "without a click");
        let _ = rt.handle_sdl_key(SDL_SCANCODE_A, SDL_KMOD_NONE, true, false, &mut sink);
        assert_eq!(rt.controller().held_inputs().len(), 1);
        drop(rt);
        host.join().unwrap();
    }
}

/// Nightjar blackens Work's windows while the person is in another program.
#[test]
fn a_new_window_does_not_open_black_while_work_is_paused() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        for list in 1..=2 {
            let id = [0x90 + list as u8; 16];
            let tracks = tracks_of(&[10, 20], list);
            server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
        }
        while transport.receive().is_ok() {}
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    let draw = |rt: &mut WorkSessionRuntime<FakeWindowBackend>, list| {
        let window = window_key(20, list);
        assert!(rt.windows.upload_decoded_frame(window, &picture(window)));
    };
    draw(&mut rt, 1);
    let _ = rt.handle_focus_loss(&mut sink);
    // Longer than a new window waits for its first picture.
    let paused = Instant::now();
    while paused.elapsed() < Duration::from_millis(2100) {
        poll_a_while(&mut rt, &mut sink);
    }
    assert!(rt.windows().waits_for_a_new_window(), "opened black");

    rt.handle_window_focus(window_key(10, 1));
    poll_while(&mut rt, &mut sink, |rt| {
        !had_a_picture(rt, window_key(20, 2))
    });
    assert!(rt.windows().waits_for_a_new_window());
    draw(&mut rt, 2);
    poll_while(&mut rt, &mut sink, |rt| {
        rt.windows().waits_for_a_new_window()
    });
    assert!(!rt.windows().waits_for_a_new_window());
    drop(rt);
    host.join().unwrap();
}

/// Work goes on with a click into one of its windows, so a pause must never be without one. But
/// the person is in another program, and that one keeps the keyboard.
#[test]
fn a_new_window_opens_quietly_during_a_pause_when_it_is_the_only_one_left() {
    // It waited hidden beside the other one, or it is there for the first time.
    for (before, left) in [(&[10, 20][..], 20), (&[10], 30)] {
        let (server, ticket, record, client_id) = loopback_pc();
        let token = ticket.attachment_token.clone();
        let generation = ticket.generation;
        // The only window gets the PC's keyboard with its first picture, and lets go of it before
        // the next list.
        let alone = before.len() == 1;
        let host = std::thread::spawn(move || {
            let mut transport = accept(server, &token, generation);
            for (list, windows) in [(1, before), (2, &[left])] {
                let id = [0xa0 + list as u8; 16];
                let tracks = tracks_of(windows, list);
                server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
                if alone && list == 1 {
                    assert!(is_input_bind(&transport.receive().unwrap()));
                    accept_input(&mut transport, &token, generation, [0xa5; 16]).unwrap();
                    assert!(transport.receive().unwrap().starts_with(b"RWST"));
                }
            }
            // From here on Work is paused, and Nightjar asks for nothing.
            while let Ok(raw) = transport.receive() {
                assert!(!raw.starts_with(b"RWBN"), "asked for {:?}", raw.get(5));
            }
        });

        let mut rt = connect(ticket, &record, &client_id).unwrap();
        let mut sink = NoopVideoSink::default();
        drain_video_bind(&mut rt, &mut sink);
        assert_eq!(rt.windows().waits_for_a_new_window(), !alone);
        poll_while(&mut rt, &mut sink, |rt| alone && !rt.has_input_route());
        assert_eq!(rt.has_input_route(), alone);
        rt.request_video_renegotiation();
        let _ = rt.handle_focus_loss(&mut sink);
        let left = window_key(left, 2);
        poll_while(&mut rt, &mut sink, |rt| {
            rt.windows().surface_keys() != [left] || rt.windows().waits_for_a_new_window()
        });
        assert_eq!(rt.windows().surface_keys(), [left]);
        assert!(!rt.windows().waits_for_a_new_window(), "no window to click");
        let handle = rt.windows().handle_for(left).unwrap();
        let screen = rt.windows().backend();
        assert_eq!(screen.opened_in_a_pause, [handle]);
        assert_eq!(
            screen.windows[&handle].focus_count, 0,
            "pulled to the front"
        );
        assert!(rt.is_soft_suspended());
        drop(rt);
        host.join().unwrap();
    }
}

/// Its first picture got lost while it was still hidden. It counts as in view all the same, or
/// nobody would ask for another picture before it opens black.
#[test]
fn a_new_window_that_lost_its_first_picture_gets_another_one_before_it_opens() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        for list in 1..=2 {
            let id = [0x80 + list as u8; 16];
            let tracks = tracks_of(&[10, 20], list);
            server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
        }
        while transport.receive().is_ok() {}
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    assert!(rt.windows().waits_for_a_new_window());
    let later = Instant::now() + Duration::from_secs(60);
    assert!(rt.windows_go_on(later));
    rt.note_lost_picture(window_key(20, 1));
    assert!(!rt.windows_go_on(later), "the note about it would go");
    poll_while(&mut rt, &mut sink, |rt| {
        !had_a_picture(rt, window_key(20, 2))
    });
    assert!(had_a_picture(&rt, window_key(20, 2)));
    assert!(rt.windows().waits_for_a_new_window(), "asked too late");
    drop(rt);
    host.join().unwrap();
}

/// Every list of the PC gives its windows a new incarnation. A PC with 8.1.0 or older gives them new
/// numbers too, so its windows can't be told from others.
#[test]
fn the_window_in_use_keeps_the_input_when_another_one_opens() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let lists: [&[u64]; 3] = [&[10, 20], &[10, 20, 30], &[110, 120, 130]];
        for (list, windows) in (1..).zip(lists) {
            let id = [0x40 + list as u8; 16];
            let tracks = tracks_of(windows, list);
            server_accept_video_bind(&mut transport, &token, generation, id, &tracks);
            if list < 3 {
                assert!(is_input_bind(&transport.receive().unwrap()));
                accept_input(&mut transport, &token, generation, [0x50 + list as u8; 16]).unwrap();
                assert!(transport.receive().unwrap().starts_with(b"RWST"));
            }
        }
        while let Ok(raw) = transport.receive() {
            assert!(!is_input_bind(&raw), "input for a window nobody chose");
        }
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    let (key, shows) = (window_key, had_a_picture);
    drain_video_bind(&mut rt, &mut sink);
    assert_eq!(rt.controller().focused(), None, "a choice of the person");
    // The no-op sink does not draw the second window. Open it before giving it focus.
    let chosen = key(20, 1);
    assert!(rt.windows.upload_decoded_frame(chosen, &picture(chosen)));
    poll_while(&mut rt, &mut sink, |rt| rt.windows().waits_for_a_new_window());
    assert!(!rt.windows().waits_for_a_new_window());
    rt.handle_window_focus(chosen);
    poll_while(&mut rt, &mut sink, |rt| rt.input_surface().is_none());
    assert_eq!(rt.input_surface(), Some(key(20, 1)));
    let open = [10, 20].map(|window| rt.windows().handle_for(key(window, 1)));

    rt.request_video_renegotiation();
    poll_while(&mut rt, &mut sink, |rt| !shows(rt, key(30, 2)));
    // It opens here without taking the focus.
    let new = key(30, 2);
    assert!(rt.windows.upload_decoded_frame(new, &picture(new)));
    poll_while(&mut rt, &mut sink, |rt| {
        rt.input_surface() != Some(key(20, 2))
    });
    assert_eq!(rt.input_surface(), Some(key(20, 2)), "without a gesture");
    assert!(shows(&rt, key(30, 2)));
    assert_eq!(
        [10, 20].map(|window| rt.windows().handle_for(key(window, 2))),
        open
    );

    rt.request_video_renegotiation();
    poll_while(&mut rt, &mut sink, |rt| !shows(rt, key(120, 3)));
    poll_a_while(&mut rt, &mut sink);
    assert!([110, 120, 130].into_iter().all(|w| shows(&rt, key(w, 3))));
    assert_eq!(rt.windows().surface_count(), 3);
    assert_eq!(
        (rt.controller().focused(), rt.input_surface()),
        (None, None)
    );
    drop(rt);
    host.join().unwrap();
}

#[test]
fn host_stopped_input_waits_for_explicit_refocus_and_never_loops_on_presented_frames() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let (stopped_tx, stopped_rx) = std::sync::mpsc::channel::<()>();
    let (checked_tx, checked_rx) = std::sync::mpsc::channel::<()>();
    let (checked_ok_tx, checked_ok_rx) = std::sync::mpsc::channel::<()>();
    let (close_tx, close_rx) = std::sync::mpsc::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        const HEVC_IDR: &[u8] =
            include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
        let mut transport = accept(server, &token, generation);
        let keys = accept_desktop(&mut transport, &token, generation, 0x41);

        // Initial input bind accepted, then one real key is delivered.
        let raw = transport.receive().expect("initial input bind");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&4));
        let mut input_ch = None;
        transport
            .respond(|srv, raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, raw)?;
                let (ch, reply) = verified.input([0x42; 16])?;
                input_ch = Some(ch);
                send_reply(send, &reply)
            })
            .expect("accept initial input bind");
        let key_raw = transport.receive().expect("initial input key");
        assert!(input_ch.unwrap().open(&key_raw).is_ok());

        // Host stops input on its own (for example local focus changed),
        // then real RWVD pictures keep arriving while the client is blocked.
        let route = transport
            .route(Service::Input)
            .cloned()
            .expect("active server input route");
        transport.stop(&route).expect("host stop input");
        for frame_num in 2..=5 {
            for rec in test_aes_gcm::build_rwvd_idr_records(
                generation, 10, 1, &keys[0], frame_num, HEVC_IDR,
            ) {
                transport.send(&rec).expect("send suppressed RWVD frame");
            }
        }
        stopped_tx.send(()).unwrap();

        // Client presents several frames/reconciles while blocked; no
        // automatic RWBN input rebind may cross the wire.
        checked_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        match transport.receive_if_ready() {
            Ok(None) => {}
            Ok(Some(raw)) => panic!("unexpected auto input rebind after host stop: {raw:?}"),
            Err(err) => panic!("unexpected transport error after host stop: {err:?}"),
        }
        checked_ok_tx.send(()).unwrap();

        // Explicit refocus is the reset gesture and binds a fresh route.
        let raw = transport.receive().expect("explicit refocus input bind");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&4));
        accept_input(&mut transport, &token, generation, [0x43; 16])
            .expect("accept explicit refocus input bind");
        let _ = close_rx.recv_timeout(Duration::from_secs(3));
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert!(rt.has_input_route());
    let surface = rt.windows().surface_keys()[0];
    let key_id = rt.controller_mut().queue_key(0x04, true).unwrap();
    rt.dispatch_input(key_id).unwrap();
    assert_eq!(rt.controller().held_inputs().len(), 1);

    let mut saw_stopped = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !saw_stopped {
        if let Ok(Some(ChannelEvent::Stopped(route))) = rt.poll_channels()
            && route.service() == Service::Input
        {
            saw_stopped = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    stopped_rx.recv_timeout(Duration::from_secs(1)).ok();
    assert!(saw_stopped, "client must observe host-input stop");
    assert!(!rt.has_input_route());
    assert!(
        rt.controller().held_inputs().is_empty(),
        "host stop must release held input without replay"
    );
    assert_eq!(rt.input_blocked_surface, Some(surface));

    // Every real presented frame re-enters reconcile_channels; none may rebind.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && rt
            .windows()
            .descriptor(surface)
            .and_then(|d| d.presented_revision)
            .is_none_or(|rev| rev < 6)
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt.windows()
            .descriptor(surface)
            .and_then(|d| d.presented_revision)
            .is_some_and(|rev| rev >= 6),
        "all suppressed host pictures must still present"
    );
    for _ in 0..5 {
        rt.reconcile_channels();
    }
    checked_tx.send(()).unwrap();
    checked_ok_rx.recv_timeout(Duration::from_secs(3)).unwrap();

    rt.handle_window_focus(surface);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert_eq!(rt.input_surface(), Some(surface));
    assert!(
        rt.controller().held_inputs().is_empty(),
        "explicit refocus must not replay old held input"
    );

    let _ = rt.handle_disconnect(&mut sink);
    let _ = close_tx.send(());
    server_thread.join().unwrap();
}

#[test]
fn host_refused_input_bind_blocks_presented_frame_retries_until_pointer_gesture() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let (refused_tx, refused_rx) = std::sync::mpsc::channel::<()>();
    let (checked_tx, checked_rx) = std::sync::mpsc::channel::<()>();
    let (checked_ok_tx, checked_ok_rx) = std::sync::mpsc::channel::<()>();
    let (post_check_tx, post_check_rx) = std::sync::mpsc::channel::<()>();
    let (post_check_ok_tx, post_check_ok_rx) = std::sync::mpsc::channel::<()>();
    let (close_tx, close_rx) = std::sync::mpsc::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        const HEVC_IDR: &[u8] =
            include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
        let mut transport = accept(server, &token, generation);
        let keys = accept_desktop(&mut transport, &token, generation, 0x51);

        // Refuse the first input bind, and the one more try.
        for _ in 0..2 {
            answer_input_bind(&mut transport, &token, generation, None);
        }
        for frame_num in 2..=5 {
            for rec in test_aes_gcm::build_rwvd_idr_records(
                generation, 10, 1, &keys[0], frame_num, HEVC_IDR,
            ) {
                transport.send(&rec).expect("send post-refusal RWVD frame");
            }
        }
        refused_tx.send(()).unwrap();

        // Presented frames and reconcile ticks must not retry the refusal.
        checked_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        match transport.receive_if_ready() {
            Ok(None) => {}
            Ok(Some(raw)) => panic!("unexpected auto input retry after refusal: {raw:?}"),
            Err(err) => panic!("unexpected transport error after refusal: {err:?}"),
        }
        checked_ok_tx.send(()).unwrap();

        // An explicit pointer gesture retries and succeeds.
        let raw = transport.receive().expect("pointer retry input bind");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&4));
        let mut input = None;
        transport
            .respond(|srv, raw, send| -> Result<(), WireError> {
                let (channel, reply) = srv.receive(&token, generation, raw)?.input([0x52; 16])?;
                input = Some(channel);
                send_reply(send, &reply)
            })
            .expect("accept pointer retry input bind");

        // The click reaches the window too, once: letters typed after it are meant for its place.
        let click = transport.receive().expect("the click");
        let (_, event) = input.unwrap().open(&click).expect("the click");
        assert!(matches!(event, WireInputEvent::Button { down: true, .. }));
        post_check_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        match transport.receive_if_ready() {
            Ok(None) => {}
            Ok(Some(raw)) => panic!("unexpected replayed input after pointer retry: {raw:?}"),
            Err(err) => panic!("unexpected transport error after pointer retry: {err:?}"),
        }
        post_check_ok_tx.send(()).unwrap();
        let _ = close_rx.recv_timeout(Duration::from_secs(3));
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    let mut refusals = 0;
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && refusals < 2 {
        match rt.poll_channels_or_teardown(&mut sink) {
            Ok(Some(ChannelEvent::Refused(Service::Input))) => refusals += 1,
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    refused_rx.recv_timeout(Duration::from_secs(1)).ok();
    assert_eq!(refusals, 2, "client must observe both refusals");
    assert!(!rt.has_input_route());
    assert!(rt.desired.input.is_none());

    let surface = rt.windows().surface_keys()[0];
    assert_eq!(rt.input_blocked_surface, Some(surface));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && rt
            .windows()
            .descriptor(surface)
            .and_then(|d| d.presented_revision)
            .is_none_or(|rev| rev < 6)
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt.windows()
            .descriptor(surface)
            .and_then(|d| d.presented_revision)
            .is_some_and(|rev| rev >= 6),
        "post-refusal pictures must still present"
    );
    for _ in 0..5 {
        rt.reconcile_channels();
    }
    checked_tx.send(()).unwrap();
    checked_ok_rx.recv_timeout(Duration::from_secs(3)).unwrap();

    // A genuine user pointer-down gesture clears the retry fence.
    rt.handle_sdl_pointer(surface, 100.0, 100.0, PointerAction::Down(1));
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert_eq!(rt.input_surface(), Some(surface));
    assert_eq!(rt.controller().held_inputs().len(), 1, "the button");
    post_check_tx.send(()).unwrap();
    post_check_ok_rx
        .recv_timeout(Duration::from_secs(3))
        .unwrap();

    let _ = rt.handle_disconnect(&mut sink);
    let _ = close_tx.send(());
    server_thread.join().unwrap();
}

#[test]
fn loopback_clipboard_file_upload_announces_offer_then_negotiates_kind7_and_sends_chunks() {
    use crate::workstation::files::open_and_hash_local_file;
    use nightjar_desktop_ui::ui::work::TransferDirection;
    use std::io::Write;
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let payload = b"clipboard-upload-payload".to_vec();
    let payload_len = payload.len() as u64;
    let digest = fingerprint(&payload);
    let expected_entry = FileEntry {
        share: 1,
        source: 77,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "clip-up.txt".into(),
    };
    let expected_entry_srv = FileEntry {
        share: 1,
        source: 77,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "clip-up.txt".into(),
    };

    let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x70);
        let mut clip_ch = None;
        while clip_ch.is_none() {
            let raw_bind = transport.receive().expect("clip bind");
            let kind = raw_bind.get(5).copied();
            transport
                .respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, raw)?;
                    match kind {
                        Some(3 | 9) => {
                            let (ch, reply) = verified.clipboard([0x71; 16], TEXT_AND_FILES)?;
                            clip_ch = Some(ch);
                            send_reply(send, &reply)?;
                        }
                        _ => {
                            let (_in_ch, reply) = verified.input([0x73; 16])?;
                            send_reply(send, &reply)?;
                        }
                    }
                    Ok(())
                })
                .expect("reply clipboard bind");
        }
        let mut clip_ch = clip_ch.unwrap();

        // Explicit user-chosen clipboard file offer arrives BEFORE RWBN kind 7.
        let offer_raw = transport.receive().expect("clipboard file offer");
        let item = clip_ch.open(&offer_raw).expect("open clipboard file offer");
        assert_eq!(item, Item::Files(vec![expected_entry_srv]));

        let raw = transport.receive().expect("kind 7 upload request");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&7));
        let expected_file = work_files::File {
            direction: FileDirection::Upload,
            share: 1,
            source: 77,
            version: 1,
            destination: 1,
            size: payload_len,
            sha256: digest,
        };
        let mut file_ch = None;
        transport
            .respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, req_raw)?;
                let (_req, ch, reply) = verified.file([0x72; 16], expected_file, false)?;
                file_ch = Some(ch);
                send_reply(send, &reply)
            })
            .expect("verify kind 7 copy upload");
        let mut file_ch = file_ch.expect("host file channel");
        let chunk = transport.receive().expect("rwft upload chunk");
        assert!(chunk.starts_with(b"RWFT"));
        match file_ch.open(&chunk).expect("open rwft upload chunk") {
            work_files::Record::Data { offset, bytes } => {
                assert_eq!(offset, 0);
                assert_eq!(bytes.as_slice(), b"clipboard-upload-payload");
            }
            _ => panic!("expected RWFT Data chunk"),
        }
        let ack = file_ch
            .seal(&work_files::Record::Ack {
                offset: payload_len,
            })
            .expect("seal upload ack");
        transport.send(&ack).expect("send upload ack");
        let finish = transport.receive().expect("rwft upload finish");
        match file_ch.open(&finish).expect("open rwft finish") {
            work_files::Record::Finish { sha256 } => assert_eq!(sha256, digest),
            _ => panic!("expected RWFT Finish"),
        }
        // Authenticated post-bind publication failure must surface truthfully
        // and must not tear down the live video/control transport.
        let failed = file_ch
            .seal(&work_files::Record::PublicationFailed { sha256: digest })
            .expect("seal publication failure");
        transport.send(&failed).expect("send publication failure");
        let _ = chunk_tx.send(());
        let _ = transport.receive();
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    rt.sync_file_grants(true, true);
    let access = TEXT_AND_FILES;
    rt.sync_clipboard_grant(access);
    poll_while(&mut rt, &mut sink, |rt| !rt.clipboard_file_upload_ready());
    assert!(rt.clipboard_file_upload_ready());
    assert_eq!(rt.confirmed_clipboard_access(), Some(access));

    let path = std::env::temp_dir().join(format!(
        "nightjar-work-clip-upload-{}.bin",
        std::process::id()
    ));
    {
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&payload).unwrap();
    }
    let cancel = AtomicBool::new(false);
    let (handle, _hash, _size) = open_and_hash_local_file(&path, &cancel).unwrap();
    let upload_id = rt.start_clipboard_upload(&expected_entry, handle).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        rt.pump_file_transfers();
        if chunk_rx.try_recv().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        rt.file_transfer_snapshots()
            .iter()
            .find(|t| t.transfer_id == upload_id)
            .map(|t| t.direction),
        Some(TransferDirection::Upload)
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && rt.file_transfers[&upload_id].status != TransferStatus::FailedPublication
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    let managed = &rt.file_transfers[&upload_id];
    assert_eq!(managed.status, TransferStatus::FailedPublication);
    assert!(!managed.integrity_verified);
    assert!(managed.transfer.is_none());
    assert_eq!(
        managed.detail.as_deref(),
        Some(en(
            "The host could not save this file. Check the destination and send it again.",
        ))
    );
    assert!(rt.is_active());
    assert!(rt.has_live_channels());
    assert_eq!(rt.active_transfer_id, None);
    assert!(!rt.needs_transport_reset());
    assert!(!rt.has_transport_failed());
    assert!(
        rt.poll_channels_or_teardown(&mut sink).is_ok(),
        "publication failure must leave the transport live"
    );
    let _ = std::fs::remove_file(&path);
    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn desktop_pending_download_cancel_defers_cleanup_and_retires_new_stream_after_reply() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"pending-cancel-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let (request_tx, request_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (rwfc_tx, rwfc_rx) = std::sync::mpsc::channel::<[u8; 16]>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x80);
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                let _ = request_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(3));
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_req, _ch, reply) =
                            verified.direct_file([0x82; 16], expected_file, 12)?;
                        send_reply(send, &reply)
                    })
                    .expect("reply pending direct download");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut transport, &token, generation, [0x81; 16])
                    .expect("reply input bind");
            } else if raw.starts_with(b"RWFC") {
                transport
                    .handle_file_cancel(&raw, |stream| {
                        assert_eq!(stream, [0x82; 16]);
                        Ok(())
                    })
                    .expect("handle pending cancel");
                let _ = rwfc_tx.send([0x82; 16]);
            }
        }
        transport.close();
    });

    let (mut rt, mut sink) = connect_file_session(ticket, &record, &client_id, true);
    let stat = pc_file("pending-cancel.bin", &payload);
    let dl_id = rt.start_direct_download(7, &stat, 12, None).unwrap();
    request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(rt.pending_file.is_some());
    let staging_path = rt.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("staging path while pending");
    assert!(staging_path.exists());
    assert!(rt.cancel_file_transfer(dl_id));
    assert_eq!(rt.file_transfers[&dl_id].status, TransferStatus::Cancelled);
    assert!(rt.pending_file.is_some(), "slot stays reserved until reply");
    assert!(
        staging_path.exists(),
        "staging handle is still owned by the pending negotiation"
    );
    release_tx.send(()).unwrap();
    let mut seen = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && (rt.pending_file.is_some() || seen.is_none()) {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        if let Ok(stream) = rwfc_rx.try_recv() {
            seen = Some(stream);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seen, Some([0x82; 16]));
    assert!(rt.pending_file.is_none());
    let managed = &rt.file_transfers[&dl_id];
    assert_eq!(managed.status, TransferStatus::Cancelled);
    assert!(managed.transfer.is_none());
    assert!(managed.staging_path.is_none());
    assert!(managed.staging_reservation.is_none());
    assert!(
        !staging_path.exists(),
        "staging must unlink only after the negotiation handle drops"
    );
    assert_eq!(rt.active_transfer_id, None);
    assert!(!rt.needs_transport_reset());
    assert!(!rt.has_transport_failed());
    assert!(rt.is_active());
    assert!(rt.has_live_channels());
    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn desktop_pending_download_teardown_cleans_staging_after_dropping_negotiation() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"pending-teardown-payload".to_vec();
    let (request_tx, request_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x88);
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                let _ = request_tx.send(());
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut transport, &token, generation, [0x89; 16])
                    .expect("reply input bind");
            }
        }
        transport.close();
    });

    let (mut rt, mut sink) = connect_file_session(ticket, &record, &client_id, false);
    let stat = pc_file("pending-teardown.bin", &payload);
    let dl_id = rt.start_direct_download(7, &stat, 12, None).unwrap();
    request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let staging_path = rt.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("staging path while pending");
    assert!(staging_path.exists());
    let _ = rt.handle_disconnect(&mut sink);
    assert!(rt.pending_file.is_none());
    let managed = &rt.file_transfers[&dl_id];
    assert_eq!(managed.status, TransferStatus::FailedIntegrity);
    assert_eq!(
        managed.detail.as_deref(),
        Some(en("Connection lost; confirm resume after reattaching."))
    );
    assert!(managed.transfer.is_none());
    assert!(managed.staging_path.is_none());
    assert!(managed.staging_reservation.is_none());
    assert!(
        !staging_path.exists(),
        "teardown must unlink staging only after the negotiation handle drops"
    );
    assert_eq!(rt.active_transfer_id, None);
    if let Some(detached) = rt.into_detached_session() {
        assert!(detached.transfers.is_empty());
    }
    server_thread.join().unwrap();
}

#[test]
fn desktop_paused_resume_failure_cancels_old_stream_on_capable_host() {
    use std::time::Duration;

    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let payload = b"resume-failure-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let token1 = "resume_fail_tok_1".to_owned();
    let token2 = "resume_fail_tok_2".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let generation = 11u64;
    let (rwfc_tx, rwfc_rx) = std::sync::mpsc::channel::<[u8; 16]>();
    let server_thread = std::thread::spawn(move || {
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x80);
        while let Ok(raw) = t1.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                t1.respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, req_raw)?;
                    let (_req, _ch, reply) = verified.direct_file([0x83; 16], expected_file, 12)?;
                    send_reply(send, &reply)
                })
                .expect("reply direct download");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t1, &token1_srv, generation, [0x81; 16])
                    .expect("reply input bind");
            }
        }
        t1.close();

        let generation2 = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation2);
        let _ = accept_desktop(&mut t2, &token2_srv, generation2, 0x89);
        while let Ok(raw) = t2.receive() {
            if raw.starts_with(b"RWBN") {
                accept_input(&mut t2, &token2_srv, generation2, [0x8A; 16])
                    .expect("reply input bind");
            } else if raw.starts_with(b"RWFC") {
                t2.handle_file_cancel(&raw, |stream| {
                    assert_eq!(stream, [0x83; 16]);
                    Ok(())
                })
                .expect("handle old paused stream cancel");
                let _ = rwfc_tx.send([0x83; 16]);
            }
        }
        t2.close();
    });

    let record = test_record(server_id.certificate_pem());
    let (mut rt1, mut sink) =
        connect_file_session(test_ticket_with(&token1, port1), &record, &client_id, true);
    let stat = pc_file("resume-failure.bin", &payload);
    let dl_id = rt1.start_direct_download(7, &stat, 12, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && (rt1.pending_file.is_some() || rt1.file_transfers[&dl_id].transfer.is_none())
    {
        let _ = rt1.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt1.pending_file.is_none());
    assert!(rt1.file_transfers[&dl_id].transfer.is_some());
    let staging_path = rt1.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("staging path retained");
    let _ = rt1.handle_disconnect(&mut sink);
    let detached = rt1
        .into_detached_session()
        .expect("paused transfer detached");
    assert_eq!(detached.transfers.len(), 1);

    let mut ticket2 = test_ticket();
    ticket2.attachment_token = token2;
    ticket2.generation = generation + 1;
    ticket2.work_port = port2;
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    drain_video_bind(&mut rt2, &mut sink);
    rt2.set_capabilities(WorkstationCapabilities {
        files_download: true,
        file_cancel: true,
        ..Default::default()
    });
    rt2.sync_file_grants(true, true);
    settle_loopback_channels(&mut rt2, &mut sink);
    std::fs::write(&staging_path, b"tampered").unwrap();
    let err = rt2
        .resume_file_transfer(dl_id, true)
        .expect_err("tampered staging must fail resume locally");
    assert_eq!(err, en("Resume consent was refused."));
    assert_eq!(
        rwfc_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        [0x83; 16]
    );
    let managed = &rt2.file_transfers[&dl_id];
    assert_eq!(managed.status, TransferStatus::FailedIntegrity);
    assert_eq!(
        managed.detail.as_deref(),
        Some(en("Resume consent was refused."))
    );
    assert!(managed.transfer.is_none());
    assert!(managed.stream_id.is_none());
    assert!(managed.staging_path.is_none());
    assert!(managed.staging_reservation.is_none());
    assert!(!staging_path.exists());
    assert_eq!(rt2.active_transfer_id, None);
    assert!(rt2.pending_file.is_none());
    assert!(!rt2.needs_transport_reset());
    assert!(rt2.pending_file_cancels.is_empty());
    assert!(rt2.is_active());
    assert!(rt2.has_live_channels());
    let _ = rt2.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn desktop_paused_resume_refusal_cancels_old_stream_on_capable_host() {
    use std::time::Duration;

    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let payload = b"resume-refusal-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let token1 = "resume_refuse_tok_1".to_owned();
    let token2 = "resume_refuse_tok_2".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let generation = 11u64;
    let (rwfc_tx, rwfc_rx) = std::sync::mpsc::channel::<[u8; 16]>();
    let server_thread = std::thread::spawn(move || {
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x80);
        while let Ok(raw) = t1.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                t1.respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, req_raw)?;
                    let (_req, _ch, reply) = verified.direct_file([0x86; 16], expected_file, 12)?;
                    send_reply(send, &reply)
                })
                .expect("reply direct download");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t1, &token1_srv, generation, [0x81; 16])
                    .expect("reply input bind");
            }
        }
        t1.close();

        let generation2 = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation2);
        let _ = accept_desktop(&mut t2, &token2_srv, generation2, 0x89);
        while let Ok(raw) = t2.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&8) {
                let refused = t2.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token2_srv, generation2, req_raw)?;
                    Err(WireError::Denied)
                });
                assert_eq!(refused, Err(WireError::Denied));
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t2, &token2_srv, generation2, [0x8A; 16])
                    .expect("reply input bind");
            } else if raw.starts_with(b"RWFC") {
                t2.handle_file_cancel(&raw, |stream| {
                    assert_eq!(stream, [0x86; 16]);
                    Ok(())
                })
                .expect("handle old paused stream cancel");
                let _ = rwfc_tx.send([0x86; 16]);
            }
        }
        t2.close();
    });

    let record = test_record(server_id.certificate_pem());
    let (mut rt1, mut sink) =
        connect_file_session(test_ticket_with(&token1, port1), &record, &client_id, true);
    let stat = pc_file("resume-refusal.bin", &payload);
    let dl_id = rt1.start_direct_download(7, &stat, 12, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && (rt1.pending_file.is_some() || rt1.file_transfers[&dl_id].transfer.is_none())
    {
        let _ = rt1.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt1.file_transfers[&dl_id].transfer.is_some());
    let staging_path = rt1.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("staging path retained");
    let _ = rt1.handle_disconnect(&mut sink);
    let detached = rt1
        .into_detached_session()
        .expect("paused transfer detached");

    let mut ticket2 = test_ticket();
    ticket2.attachment_token = token2;
    ticket2.generation = generation + 1;
    ticket2.work_port = port2;
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    drain_video_bind(&mut rt2, &mut sink);
    rt2.set_capabilities(WorkstationCapabilities {
        files_download: true,
        file_cancel: true,
        ..Default::default()
    });
    rt2.sync_file_grants(true, true);
    settle_loopback_channels(&mut rt2, &mut sink);
    rt2.resume_file_transfer(dl_id, true).unwrap();
    let mut seen = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && (rt2.pending_file.is_some() || seen.is_none()) {
        let _ = rt2.poll_channels_or_teardown(&mut sink);
        if let Ok(stream) = rwfc_rx.try_recv() {
            seen = Some(stream);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seen, Some([0x86; 16]));
    assert!(rt2.pending_file.is_none());
    let managed = &rt2.file_transfers[&dl_id];
    assert_eq!(managed.status, TransferStatus::FailedIntegrity);
    assert_eq!(
        managed.detail.as_deref(),
        Some(en("File channel negotiation was rejected by the host."))
    );
    assert!(managed.transfer.is_none());
    assert!(managed.stream_id.is_none());
    assert!(managed.staging_path.is_none());
    assert!(managed.staging_reservation.is_none());
    assert!(!staging_path.exists());
    assert_eq!(rt2.active_transfer_id, None);
    assert!(!rt2.needs_transport_reset());
    assert!(rt2.pending_file_cancels.is_empty());
    assert!(rt2.is_active());
    assert!(rt2.has_live_channels());
    let _ = rt2.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn desktop_active_download_chunk_error_cancels_current_stream_and_stays_live() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"chunk-error-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let (rwfc_tx, rwfc_rx) = std::sync::mpsc::channel::<[u8; 16]>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x80);
        let mut served = false;
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                if !served {
                    served = true;
                    transport
                        .respond(|srv, req_raw, send| -> Result<(), WireError> {
                            let verified = srv.receive(&token, generation, req_raw)?;
                            let (_req, _ch, reply) =
                                verified.direct_file([0x84; 16], expected_file, 12)?;
                            send_reply(send, &reply)
                        })
                        .expect("reply direct download");
                    let mut malformed = vec![0u8; 65];
                    malformed[..4].copy_from_slice(b"RWFT");
                    malformed[4] = 1;
                    malformed[5] = 1;
                    malformed[6] = 1;
                    malformed[8..16].copy_from_slice(&generation.to_le_bytes());
                    transport
                        .send(&malformed)
                        .expect("send malformed rwft chunk");
                } else {
                    transport
                        .respond(|srv, req_raw, _send| -> Result<(), WireError> {
                            let _ = srv.receive(&token, generation, req_raw)?;
                            Err(WireError::Denied)
                        })
                        .ok();
                }
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut transport, &token, generation, [0x81; 16])
                    .expect("reply input bind");
            } else if raw.starts_with(b"RWFC") {
                transport
                    .handle_file_cancel(&raw, |stream| {
                        assert_eq!(stream, [0x84; 16]);
                        Ok(())
                    })
                    .expect("handle active stream cancel");
                let _ = rwfc_tx.send([0x84; 16]);
            }
        }
        transport.close();
    });

    let (mut rt, mut sink) = connect_file_session(ticket, &record, &client_id, true);
    let stat = pc_file("chunk-error.bin", &payload);
    let dl_id = rt.start_direct_download(7, &stat, 12, None).unwrap();
    let mut seen = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && (rt.file_transfers[&dl_id].status == TransferStatus::InProgress || seen.is_none())
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        if let Ok(stream) = rwfc_rx.try_recv() {
            seen = Some(stream);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seen, Some([0x84; 16]));
    let managed = &rt.file_transfers[&dl_id];
    assert_eq!(managed.status, TransferStatus::FailedIntegrity);
    assert_eq!(
        managed.detail.as_deref(),
        Some(en("Download chunk was rejected."))
    );
    assert!(managed.transfer.is_none());
    assert!(managed.stream_id.is_none());
    assert!(managed.staging_path.is_none());
    assert!(managed.staging_reservation.is_none());
    assert_eq!(rt.active_transfer_id, None);
    assert!(!rt.needs_transport_reset());
    assert!(!rt.has_transport_failed());
    assert!(rt.pending_file_cancels.is_empty());
    assert!(rt.is_active());
    assert!(rt.has_live_channels());
    let stat2 = FileEntrySummary {
        entry_id: 502,
        name: "after-error.bin".into(),
        ..stat
    };
    let next_id = rt
        .start_direct_download(7, &stat2, 12, None)
        .expect("same live connection must accept another transfer after RWFC");
    assert_ne!(next_id, dl_id);
    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn desktop_detached_cancel_retires_paused_stream_on_reattach_before_new_activity() {
    verify_detached_cancellation(false);
}

#[test]
fn desktop_unacknowledged_cancel_retries_on_authorized_reattach() {
    verify_detached_cancellation(true);
}

fn verify_detached_cancellation(cancel_before_disconnect: bool) {
    use std::time::Duration;

    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let payload = b"detached-cancel-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let token1 = "detached_cancel_tok_1".to_owned();
    let token2 = "detached_cancel_tok_2".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let generation = 11u64;
    let (rwfc_tx, rwfc_rx) = std::sync::mpsc::channel::<[u8; 16]>();
    let (lost_tx, lost_rx) = std::sync::mpsc::channel();
    let server_thread = std::thread::spawn(move || {
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x80);
        while let Ok(raw) = t1.receive() {
            if raw.starts_with(b"RWFC") {
                // The socket write completed, but the original connection
                // disappeared before the host acted or sent its receipt.
                assert!(cancel_before_disconnect);
                lost_tx.send(()).unwrap();
                break;
            }
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                t1.respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, req_raw)?;
                    let (_req, _ch, reply) = verified.direct_file([0x85; 16], expected_file, 12)?;
                    send_reply(send, &reply)
                })
                .expect("reply direct download");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t1, &token1_srv, generation, [0x81; 16])
                    .expect("reply input bind");
            }
        }
        t1.close();

        let generation2 = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation2);
        let _ = accept_desktop(&mut t2, &token2_srv, generation2, 0x89);
        while let Ok(raw) = t2.receive() {
            if raw.starts_with(b"RWFC") {
                t2.handle_file_cancel(&raw, |stream| {
                    assert_eq!(stream, [0x85; 16]);
                    Ok(())
                })
                .expect("handle detached paused stream cancel");
                let _ = rwfc_tx.send([0x85; 16]);
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t2, &token2_srv, generation2, [0x8A; 16]).ok();
            }
        }
        t2.close();
    });

    let record = test_record(server_id.certificate_pem());
    let (mut rt1, mut sink) =
        connect_file_session(test_ticket_with(&token1, port1), &record, &client_id, true);
    let stat = pc_file("detached-cancel.bin", &payload);
    let dl_id = rt1.start_direct_download(7, &stat, 12, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && (rt1.pending_file.is_some() || rt1.file_transfers[&dl_id].transfer.is_none())
    {
        let _ = rt1.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    let staging_path = rt1.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("staging path retained");
    if cancel_before_disconnect {
        assert!(rt1.cancel_file_transfer(dl_id));
        lost_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(rt1.pending_file_cancels.is_empty());
    }
    let _ = rt1.handle_disconnect(&mut sink);
    let mut detached = rt1
        .into_detached_session()
        .expect("paused transfer detached");
    if cancel_before_disconnect {
        assert!(!detached.transfers.contains_key(&dl_id));
    } else {
        assert!(detached.cancel_file_transfer(dl_id));
        assert_eq!(detached.transfers[&dl_id].status, TransferStatus::Cancelled);
        assert!(detached.transfers[&dl_id].transfer.is_none());
        assert!(detached.transfers[&dl_id].staging_path.is_none());
        assert!(detached.transfers[&dl_id].staging_reservation.is_none());
    }
    assert!(!staging_path.exists());
    assert_eq!(detached.pending_file_cancels, vec![[0x85; 16]]);

    let mut ticket2 = test_ticket();
    ticket2.attachment_token = token2;
    ticket2.generation = generation + 1;
    ticket2.work_port = port2;
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    drain_video_bind(&mut rt2, &mut sink);
    rt2.set_capabilities(WorkstationCapabilities {
        files_download: true,
        file_cancel: true,
        ..Default::default()
    });
    assert_eq!(
        rwfc_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        [0x85; 16]
    );
    rt2.sync_file_grants(true, true);
    settle_loopback_channels(&mut rt2, &mut sink);
    assert!(rt2.pending_file_cancels.is_empty());
    assert!(rt2.file_transfers.is_empty());
    assert!(!rt2.needs_transport_reset());
    assert!(rt2.is_active());
    assert!(rt2.has_live_channels());
    let stat2 = FileEntrySummary {
        entry_id: 502,
        name: "after-detached-cancel.bin".into(),
        ..stat
    };
    let next_id = rt2
        .start_direct_download(7, &stat2, 12, None)
        .expect("new activity allowed after queued RWFC is delivered");
    assert_ne!(next_id, dl_id);
    let _ = rt2.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn desktop_pending_cancel_local_accept_failure_projects_connection_loss_and_cleans_staging() {
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"pending-loss-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let (request_tx, request_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x80);
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                let _ = request_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(3));
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_req, _ch, reply) =
                            verified.direct_file([0x87; 16], expected_file, 12)?;
                        send_reply(send, &reply)
                    })
                    .expect("reply direct download");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut transport, &token, generation, [0x81; 16])
                    .expect("reply input bind");
            }
        }
        transport.close();
    });

    let (mut rt, mut sink) = connect_file_session(ticket, &record, &client_id, false);
    let stat = pc_file("pending-loss.bin", &payload);
    let dl_id = rt.start_direct_download(7, &stat, 12, None).unwrap();
    request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let staging_path = rt.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("staging path while pending");
    assert!(rt.cancel_file_transfer(dl_id));
    std::fs::write(&staging_path, b"mutated").unwrap();
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let report = loop {
        match rt.poll_channels_or_teardown(&mut sink) {
            Err(report) => break report,
            Ok(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(_) => panic!("local accept failure must project connection loss"),
        }
    };
    assert_eq!(report.reason, TeardownReason::ConnectionLost);
    assert!(!rt.is_active());
    assert!(!rt.has_live_channels());
    assert_eq!(rt.phase(), Phase::Detached);
    assert!(rt.pending_file.is_none());
    assert_eq!(rt.active_transfer_id, None);
    let managed = &rt.file_transfers[&dl_id];
    assert_eq!(managed.status, TransferStatus::Cancelled);
    assert!(managed.transfer.is_none());
    assert!(managed.staging_path.is_none());
    assert!(managed.staging_reservation.is_none());
    assert!(!staging_path.exists());
    server_thread.join().unwrap();
}

#[test]
fn loopback_clipboard_rgba_image_large_text_and_isolated_microphone() {
    use nightjar_desktop_media::workstation::audio::{NoopWorkMicSource, WORK_MIC_BLOCK_SAMPLES};
    use std::time::Duration;

    #[derive(Default)]
    struct FakeOsClip {
        text: Option<String>,
        image: Option<(u32, u32, Vec<u8>)>,
    }
    impl WorkClipboardBackend for FakeOsClip {
        fn get_text(&self) -> Result<Option<String>, String> {
            Ok(self.text.clone())
        }
        fn set_text(&mut self, text: &str) -> Result<(), String> {
            self.text = Some(text.to_owned());
            self.image = None;
            Ok(())
        }
        fn get_image_rgba(&self) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
            Ok(self.image.clone())
        }
        fn set_image_rgba(&mut self, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
            self.image = Some((w, h, rgba.to_vec()));
            self.text = None;
            Ok(())
        }
    }

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let rgba = vec![0x7Fu8; 32 * 32 * 4];
    let rgba_expected = rgba.clone();
    let big_inbound_text = "Workstation-Line-".repeat(1500); // > 25 KiB (> 8 KiB!)
    let big_inbound_srv = big_inbound_text.clone();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);

        // 0. Accept initial RWBN kind 5 video bind from dial_and_attach (B1).
        let _ = accept_desktop(&mut transport, &token, generation, 0x50);

        // 1. Accept Service::Input (auto-bound after presentation), Clipboard, and Microphone.
        let mut clip_ch = None;
        let mut mic_ch = None;
        while clip_ch.is_none() || mic_ch.is_none() {
            let raw_bind = transport.receive().expect("service bind");
            let kind = raw_bind.get(5).copied();
            transport
                .respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, raw)?;
                    match kind {
                        Some(3 | 9) => {
                            let (ch, reply) = verified.clipboard([0x51; 16], TEXT)?;
                            clip_ch = Some(ch);
                            send_reply(send, &reply)?;
                        }
                        Some(1 | 2) => {
                            let (ch, reply) = verified.audio([0x52; 16])?;
                            mic_ch = Some(ch);
                            send_reply(send, &reply)?;
                        }
                        _ => {
                            let (_in_ch, reply) = verified.input([0x53; 16])?;
                            send_reply(send, &reply)?;
                        }
                    }
                    Ok(())
                })
                .expect("reply bind");
        }
        let mut clip_ch = clip_ch.unwrap();
        let mut mic_ch = mic_ch.unwrap();

        // 3. Receive outbound RGBA image over interleaved clipboard!
        let img_raw = transport.receive().expect("outbound rgba image");
        let opened = clip_ch.open(&img_raw).expect("open rgba item");
        assert_eq!(
            opened,
            Item::Image {
                width: 32,
                height: 32,
                rgba: rgba_expected,
            }
        );

        // 4. Send large (> 8 KiB) inbound text from host to client over interleaved clipboard.
        let text_wire = clip_ch.seal(&Item::Text(big_inbound_srv)).unwrap();
        let clip_route = transport.route(Service::Clipboard).unwrap().clone();
        let send_ticket = transport.queue_clipboard(&clip_route, text_wire).unwrap();
        while !transport
            .flush_clipboard(&clip_route, &send_ticket)
            .unwrap()
        {}

        // 5. Receive isolated microphone 5 ms 240-sample block!
        let mic_raw = transport.receive().expect("mic pcm block");
        let mic_block = mic_ch.open(&mic_raw).expect("open mic block");
        assert_eq!(mic_block.direction(), AudioDirection::Microphone);
        assert_eq!(mic_block.samples().len(), WORK_MIC_BLOCK_SAMPLES);
        assert_eq!(mic_block.samples()[0], 4321);

        // 6. Revoking capabilities.microphone sends RWST stopping mic channel.
        let stop_mic = transport.receive().expect("stop mic");
        assert!(stop_mic.starts_with(b"RWST"));
        transport.close();
    });

    let mut runtime = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut runtime, &mut sink);
    runtime.switch_presentation(PresentationMode::AppWindows);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !runtime.has_input_route() {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }

    runtime.set_capabilities(WorkstationCapabilities {
        clipboard_image: true,
        microphone: true,
        ..Default::default()
    });
    runtime.sync_clipboard_grant(TEXT);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && runtime.routes.clipboard.is_none() {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.routes.clipboard.as_ref().unwrap().interleaved());

    runtime.sync_peripheral_grants(false, true, false);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !runtime.has_microphone_route() {
        let _ = runtime.poll_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.has_microphone_route());

    // Outbound RGBA image sync from OS clipboard (interleaved chunks flushed).
    let mut os_clip = FakeOsClip {
        text: None,
        image: Some((32, 32, rgba)),
    };
    runtime.sync_clipboard_with_os(&mut os_clip, true);
    for _ in 0..8 {
        runtime.flush_interleaved_clipboard();
    }

    // Inbound > 8 KiB text arrives and publishes cleanly to OS clipboard.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && os_clip.text.as_deref() != Some(big_inbound_text.as_str()) {
        let _ = runtime.poll_channels();
        runtime.sync_clipboard_with_os(&mut os_clip, false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(os_clip.text.as_deref(), Some(big_inbound_text.as_str()));

    // Isolated mic capture sends 240-sample block; mute sends 0; revoke stops route.
    let mut mic = NoopWorkMicSource::default();
    mic.push_scripted_samples(&vec![4321i16; WORK_MIC_BLOCK_SAMPLES]);
    assert_eq!(runtime.pump_microphone_from_source(&mut mic), 1);

    mic.set_muted(true);
    mic.push_scripted_samples(&vec![999i16; WORK_MIC_BLOCK_SAMPLES]);
    assert_eq!(runtime.pump_microphone_from_source(&mut mic), 0);

    runtime.set_capabilities(WorkstationCapabilities {
        clipboard_image: true,
        microphone: false,
        ..Default::default()
    });
    assert!(!runtime.has_microphone_route());

    server_thread.join().unwrap();
}

#[test]
fn loopback_direct_file_download_disconnect_resume_and_direct_upload_wire_contract() {
    use crate::workstation::files::open_and_hash_local_file;
    use std::io::Write;

    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let server3 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let port3 = server3.port();

    let dl_payload = b"wave19c-direct-download-payload".to_vec();

    let ul_payload = b"wave19c-direct-upload-payload-bytes".to_vec();
    let ul_sha = fingerprint(&ul_payload);

    let expected_dl_file = pc_file_download(&dl_payload);
    let prep = PreparedUpload {
        share_id: 7,
        source_id: 801,
        destination_id: 901,
        version: 2,
        policy_revision: 12,
    };
    let expected_ul_file = work_files::File {
        direction: FileDirection::Upload,
        share: prep.share_id,
        source: prep.source_id,
        version: prep.version,
        destination: prep.destination_id,
        size: ul_payload.len() as u64,
        sha256: ul_sha,
    };

    let token1 = "work_tok_file_1".to_owned();
    let token2 = "work_tok_file_2".to_owned();
    let token3 = "work_tok_file_3".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let token3_srv = token3.clone();
    let generation = 11u64;

    // Server enforces the REAL host single-active-transfer state machine (`transfer: Option<...>`).
    let server_thread = std::thread::spawn(move || {
        // Connection 1: initial video bind, optional input bind, then RWBN kind 11 download.
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x60);
        loop {
            let raw1 = t1.receive().expect("c1 frame");
            if raw1.starts_with(b"RWBN") && raw1.get(5) == Some(&11) {
                t1.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, raw)?;
                    let (_req, _ch, reply) =
                        verified.direct_file([0x61; 16], expected_dl_file, 12)?;
                    send_reply(send, &reply)
                })
                .expect("verify kind 11 download");
                break;
            } else if raw1.starts_with(b"RWBN") {
                accept_input(&mut t1, &token1_srv, generation, [0x64; 16]).expect("c1 input");
            }
        }
        let _ = t1.receive();
        t1.close();

        // Connection 2: initial video bind, then RWBN kind 8 resume for the SAME transfer.
        let generation = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation);
        let _ = accept_desktop(&mut t2, &token2_srv, generation, 0x65);
        loop {
            let raw_res = t2.receive().expect("c2 frame");
            if raw_res.starts_with(b"RWBN") && raw_res.get(5) == Some(&8) {
                t2.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token2_srv, generation, raw)?;
                    let (_req, _ch, reply) = verified.file([0x62; 16], expected_dl_file, true)?;
                    send_reply(send, &reply)
                })
                .expect("verify kind 8 resume");
                break;
            } else if raw_res.starts_with(b"RWBN") {
                accept_input(&mut t2, &token2_srv, generation, [0x66; 16]).expect("c2 input");
            }
        }
        let _ = t2.receive();
        t2.close();

        // Connection 3: fresh transport after cancel reset accepts RWBN kind 11 upload + RWFT chunk.
        let mut t3 = accept(server3, &token3_srv, generation);
        let _ = accept_desktop(&mut t3, &token3_srv, generation, 0x67);
        loop {
            let raw_ul = t3.receive().expect("c3 frame");
            if raw_ul.starts_with(b"RWBN") && raw_ul.get(5) == Some(&11) {
                t3.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token3_srv, generation, raw)?;
                    let (_req, _ch, reply) =
                        verified.direct_file([0x63; 16], expected_ul_file, 12)?;
                    send_reply(send, &reply)
                })
                .expect("verify kind 11 upload");
                break;
            } else if raw_ul.starts_with(b"RWBN") {
                accept_input(&mut t3, &token3_srv, generation, [0x68; 16]).expect("c3 input");
            }
        }
        let chunk = t3.receive().expect("rwft upload chunk");
        assert!(chunk.starts_with(b"RWFT"));
        t3.close();
    });

    let record = test_record(server_id.certificate_pem());
    let mut ticket1 = test_ticket();
    ticket1.attachment_token = token1;
    ticket1.work_port = port1;

    let mut rt1 = connect(ticket1, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt1, &mut sink);
    rt1.switch_presentation(PresentationMode::AppWindows);
    poll_while(&mut rt1, &mut sink, |rt| !rt.has_input_route());
    rt1.set_capabilities(WorkstationCapabilities {
        files_download: true,
        ..Default::default()
    });
    rt1.sync_file_grants(true, true);

    let stat = pc_file("spec.bin", &dl_payload);
    let dl_id = rt1.start_direct_download(7, &stat, 12, None).unwrap();
    poll_while(&mut rt1, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt1.pending_file.is_none());
    assert!(rt1.has_active_file_transfer());

    // Disconnect preserves WindowController + paused resumable transfer!
    let old_stamp = rt1.stamp();
    let _ = rt1.handle_disconnect(&mut sink);
    let detached = rt1
        .into_detached_session()
        .expect("detached session should preserve resumable download");
    assert_eq!(detached.transfers.len(), 1);
    assert!(detached.transfers[&dl_id].requires_fresh_consent);

    // Reconnect with fresh ticket2 and verify fresh-consent + single-active-transfer rules!
    let mut ticket2 = test_ticket();
    ticket2.attachment_token = token2;
    ticket2.generation = generation + 1;
    ticket2.work_port = port2;
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    assert_eq!(rt2.stamp().generation, old_stamp.generation + 1);
    assert!(rt2.stamp().selection_revision > old_stamp.selection_revision);
    assert!(!rt2.has_input_route() && !rt2.has_presented_frame());
    assert!(rt2.resume_file_transfer(dl_id, true).is_err());
    assert!(rt2.file_transfers[&dl_id].transfer.is_some());
    drain_video_bind(&mut rt2, &mut sink);
    poll_while(&mut rt2, &mut sink, |rt| !rt.has_input_route());
    rt2.set_capabilities(WorkstationCapabilities {
        files_download: true,
        ..Default::default()
    });
    assert!(rt2.resume_file_transfer(dl_id, true).is_err());
    assert!(rt2.file_transfers[&dl_id].requires_fresh_consent);
    rt2.sync_file_grants(true, true);

    // B3: Resume refused without explicit fresh consent!
    assert!(rt2.resume_file_transfer(dl_id, false).is_err());
    rt2.resume_file_transfer(dl_id, true).unwrap();
    poll_while(&mut rt2, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt2.pending_file.is_none());
    assert!(rt2.has_active_file_transfer());

    // Local pause/resume toggles cleanly while keeping single-active-transfer slot occupied.
    assert!(rt2.pause_file_transfer(dl_id));
    assert_eq!(
        rt2.file_transfers[&dl_id].status,
        TransferStatus::PausedResumable
    );

    let ul_path =
        std::env::temp_dir().join(format!("nightjar-work-ul-test-{}.bin", std::process::id()));
    {
        let mut f = std::fs::File::create(&ul_path).unwrap();
        f.write_all(&ul_payload).unwrap();
    }
    let cancel_flag = AtomicBool::new(false);
    let (ul_handle, ul_hash, ul_sz) = open_and_hash_local_file(&ul_path, &cancel_flag).unwrap();
    assert_eq!(ul_sz, ul_payload.len() as u64);
    assert_eq!(ul_hash, ul_sha);

    // H4: Overlapping upload while download is active (even paused) MUST be refused!
    assert!(
        rt2.start_direct_upload(&prep, "upload.bin".into(), ul_handle, ul_sz, ul_hash)
            .is_err(),
        "overlapping transfer while active transfer exists must be refused"
    );

    // H4: Cancelling a wire-bound transfer requires transport reset before starting another!
    assert!(rt2.cancel_file_transfer(dl_id));
    assert!(rt2.needs_transport_reset());
    let (ul_handle2, _, _) = open_and_hash_local_file(&ul_path, &cancel_flag).unwrap();
    assert!(
        rt2.start_direct_upload(&prep, "upload.bin".into(), ul_handle2, ul_sz, ul_hash)
            .is_err(),
        "transport reset required after cancelling wire-bound transfer"
    );
    let _ = rt2.handle_disconnect(&mut sink);

    // Fresh transport 3 starts direct upload cleanly over RWBN kind 11 + sends RWFT chunk!
    let mut ticket3 = test_ticket();
    ticket3.generation = generation + 1;
    ticket3.attachment_token = token3;
    ticket3.work_port = port3;
    let mut rt3 = connect(ticket3, &record, &client_id).unwrap();
    drain_video_bind(&mut rt3, &mut sink);
    poll_while(&mut rt3, &mut sink, |rt| !rt.has_input_route());
    rt3.sync_file_grants(true, true);
    let (ul_handle3, _, _) = open_and_hash_local_file(&ul_path, &cancel_flag).unwrap();
    let ul_id = rt3
        .start_direct_upload(&prep, "upload.bin".into(), ul_handle3, ul_sz, ul_hash)
        .unwrap();
    poll_while(&mut rt3, &mut sink, |rt| {
        !rt.file_transfers[&ul_id].awaiting_ack
    });
    assert!(rt3.file_transfers[&ul_id].awaiting_ack);
    let _ = std::fs::remove_file(&ul_path);

    server_thread.join().unwrap();
}

#[test]
fn loopback_video_negotiation_rwvd_decode_and_native_present_establishes_receipt() {
    use crate::workstation::present::SdlWorkVideoSink;
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let hevc: &'static [u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
    let track_44 = sample_video_track(44, 256, 256);
    let track_45 = sample_video_track(45, 320, 240);
    let mut track_45_resized = sample_video_track(45, 640, 480);
    track_45_resized.incarnation = 2;

    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);

        // 1. Accept initial RWBN kind 5 video bind with two tracks and derive real AES-128-GCM keys!
        let keys = server_accept_video_bind_only(
            &mut transport,
            &token,
            generation,
            [0x71; 16],
            &[track_44, track_45],
        );
        assert_eq!(keys.len(), 2);

        // 2. Deliver real encrypted RWVD records for frame 1 (HEVC IDR) on window 44!
        let records = test_aes_gcm::build_rwvd_idr_records(generation, 44, 1, &keys[0], 1, hevc);
        for rec in &records {
            transport.send(rec).expect("send RWVD packet");
        }

        // 3. Once the frame renders on FakeWindowBackend, the client establishes a REAL
        //    presentation receipt and automatically negotiates Service::Input!
        let raw_in = transport
            .receive()
            .expect("auto input bind after real render");
        assert!(raw_in.starts_with(b"RWBN"));
        accept_input(&mut transport, &token, generation, [0x72; 16])
            .expect("accept input after presentation");

        // 4. Renegotiate video: client MUST stop input (RWST) first, then host removes window 44
        //    and resizes window 45 to 640x480!
        let mut saw_input_stop = false;
        let next_raw = loop {
            let raw = transport.receive().expect("stop or video renegotiate");
            if raw.starts_with(b"RWST") {
                saw_input_stop = true;
                continue;
            }
            break raw;
        };
        assert!(
            saw_input_stop,
            "video renegotiation must stop Service::Input first"
        );
        assert!(next_raw.starts_with(b"RWBN") && matches!(next_raw.get(5), Some(5 | 6)));
        transport
            .respond(|srv, raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, raw)?;
                let (_streams, reply) =
                    verified.video([0x73; 16], &[track_45_resized], &[], None)?;
                send_reply(send, &reply)
            })
            .expect("respond updated video inventory");
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
        transport.close();
    });

    let mut runtime = connect(ticket, &record, &client_id).unwrap();
    let mut sink = SdlWorkVideoSink::new();
    let surface_44 = SurfaceKey::new(WindowId::new(44), Incarnation::new(1));
    let surface_45_v1 = SurfaceKey::new(WindowId::new(45), Incarnation::new(1));
    let surface_45_v2 = SurfaceKey::new(WindowId::new(45), Incarnation::new(2));

    // ZERO manual reconcile_snapshot, ZERO manual accept_surface_frame!
    // Poll until video binds and RWVD decodes/renders onto FakeWindowBackend.
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        let presented = runtime.has_video_receiver()
            && runtime.windows().surface_count() == 2
            && runtime
                .windows()
                .descriptor(surface_44)
                .is_some_and(|d| d.presented_revision.is_some());
        if presented {
            break;
        }
        let _ = runtime.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(runtime.has_video_receiver());
    assert_eq!(runtime.windows().surface_count(), 2);
    let desc = runtime
        .windows()
        .descriptor(surface_44)
        .expect("host-authenticated window 44 must exist");
    assert!(
        desc.presented_revision.is_some(),
        "real native render must establish presentation receipt"
    );
    let handle = runtime.windows().handle_for(surface_44).unwrap();
    let rendered_win = &runtime.windows().backend().windows[&handle];
    assert_eq!(rendered_win.presented_frames.len(), 1);
    assert!(
        !runtime.has_input_route(),
        "multi-window video install must wait for an explicit focus gesture"
    );

    // Explicitly focus the rendered window; only then may Service::Input bind.
    runtime.handle_window_focus(surface_44);
    poll_while(&mut runtime, &mut sink, |rt| !rt.has_input_route());
    assert!(
        runtime.has_input_route(),
        "Service::Input must bind after real native frame presentation and focus"
    );

    // Request renegotiation -> host removes window 44 & resizes window 45 to 640x480!
    runtime.request_video_renegotiation();
    poll_while(&mut runtime, &mut sink, |rt| {
        rt.windows().surface_count() != 1
    });
    assert_eq!(runtime.windows().surface_count(), 1);
    assert!(runtime.windows().descriptor(surface_44).is_none());
    assert!(runtime.windows().descriptor(surface_45_v1).is_none());
    let desc_45 = runtime
        .windows()
        .descriptor(surface_45_v2)
        .expect("window 45 incarnation 2 must exist after renegotiation");
    assert_eq!((desc_45.bounds.width, desc_45.bounds.height), (640, 480));

    // Empty surface inventory MUST clear all previous surfaces and cached frames!
    runtime
        .reconcile_snapshot(
            SurfaceSnapshot {
                stamp: runtime.stamp(),
                revision: 99,
                focused: None,
                surfaces: Vec::new(),
            },
            &mut sink,
        )
        .unwrap();
    assert_eq!(
        runtime.windows().surface_count(),
        0,
        "empty inventory must clear all previous surfaces"
    );
    assert_eq!(runtime.media_video().presented_surface_count(), 0);

    let _ = done_tx.send(());
    server_thread.join().unwrap();
}

fn run_direct_download_switch_resume(start_after_switch: bool, pause_before_switch: bool) {
    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let payload = b"wave20-switch-direct-download-payload".to_vec();
    let expected_file = pc_file_download(&payload);
    let token1 = "switch_direct_tok_1".to_owned();
    let token2 = "switch_direct_tok_2".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let expected1 = expected_file;
    let expected2 = expected_file;
    let generation = 11u64;

    let server_thread = std::thread::spawn(move || {
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x68);
        loop {
            let raw = t1.receive().expect("c1 frame");
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                t1.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, raw)?;
                    let (_req, _ch, reply) = verified.direct_file([0x69; 16], expected1, 12)?;
                    send_reply(send, &reply)
                })
                .expect("verify direct download negotiation");
                break;
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t1, &token1_srv, generation, [0x6A; 16])
                    .expect("accept c1 input");
            }
        }
        let _ = t1.receive();
        t1.close();

        let generation2 = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation2);
        let _ = accept_desktop(&mut t2, &token2_srv, generation2, 0x6B);
        loop {
            let raw = t2.receive().expect("c2 frame");
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&8) {
                t2.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token2_srv, generation2, raw)?;
                    let (_req, _ch, reply) = verified.file([0x6C; 16], expected2, true)?;
                    send_reply(send, &reply)
                })
                .expect("verify resumed direct download");
                break;
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t2, &token2_srv, generation2, [0x6D; 16])
                    .expect("accept c2 input");
            }
        }
        let _ = t2.receive();
        t2.close();
    });

    let record = test_record(server_id.certificate_pem());
    let mut ticket1 = test_ticket();
    ticket1.attachment_token = token1;
    ticket1.work_port = port1;
    ticket1.scope = "desktop".into();
    ticket1.resume_binding = Some("11111111111111111111111111111111".into());
    let rotated_binding = "22222222222222222222222222222222";
    let mut rt1 = connect(ticket1.clone(), &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt1, &mut sink);
    poll_while(&mut rt1, &mut sink, |rt| !rt.has_input_route());
    assert!(rt1.has_input_route());
    rt1.set_capabilities(WorkstationCapabilities {
        files_download: true,
        ..Default::default()
    });
    rt1.sync_file_grants(true, true);
    let initial_presentation = rt1.stamp().presentation;
    let mut switched = ticket1.clone();
    switched.scope = "apps".into();
    switched.resume_binding = Some(rotated_binding.into());
    if start_after_switch {
        rt1.apply_confirmed_presentation_switch(PresentationMode::AppWindows, switched.clone());
        assert_eq!(rt1.stamp().presentation, initial_presentation);
    }
    let stat = pc_file("switch.bin", &payload);
    let dl_id = rt1.start_direct_download(7, &stat, 12, None).unwrap();
    poll_while(&mut rt1, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt1.pending_file.is_none());
    let before = rt1.file_transfers[&dl_id].transfer.as_ref();
    assert!(before.is_some());
    if pause_before_switch {
        assert!(rt1.pause_file_transfer(dl_id));
        assert_eq!(
            rt1.file_transfers[&dl_id].status,
            TransferStatus::PausedResumable
        );
    }
    if !start_after_switch {
        rt1.apply_confirmed_presentation_switch(PresentationMode::AppWindows, switched);
    }
    assert_eq!(
        rt1.stamp().presentation,
        initial_presentation,
        "switch must not change the local PresentationId"
    );
    assert_eq!(rt1.ticket().scope, "apps");
    assert_eq!(
        rt1.ticket().resume_binding.as_deref(),
        Some(rotated_binding)
    );
    assert!(rt1.file_transfers[&dl_id].transfer.is_some());
    assert!(rt1.has_active_file_transfer());

    let _ = rt1.handle_disconnect(&mut sink);
    let detached = rt1
        .into_detached_session()
        .expect("switching must preserve detached resumable transfer");
    assert_eq!(detached.transfers.len(), 1);
    assert_eq!(detached.presentation, initial_presentation);
    assert_eq!(detached.scope, "apps");
    assert_eq!(detached.resume_binding.as_deref(), Some(rotated_binding));

    let mut ticket2 = ticket1;
    ticket2.attachment_token = token2;
    ticket2.work_port = port2;
    ticket2.generation = generation + 1;
    ticket2.scope = "apps".into();
    ticket2.resume_binding = Some(rotated_binding.into());
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    assert_eq!(rt2.stamp().presentation, initial_presentation);
    assert!(rt2.resume_file_transfer(dl_id, true).is_err());
    assert!(rt2.file_transfers[&dl_id].transfer.is_some());
    drain_video_bind(&mut rt2, &mut sink);
    poll_while(&mut rt2, &mut sink, |rt| !rt.has_input_route());
    assert!(rt2.has_input_route());
    rt2.set_capabilities(WorkstationCapabilities {
        files_download: true,
        ..Default::default()
    });
    rt2.sync_file_grants(true, true);
    assert!(rt2.resume_file_transfer(dl_id, false).is_err());
    rt2.resume_file_transfer(dl_id, true).unwrap();
    poll_while(&mut rt2, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt2.pending_file.is_none());
    assert!(rt2.file_transfers[&dl_id].transfer.is_some());
    assert_eq!(rt2.active_transfer_id, Some(dl_id));
    let _ = rt2.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn presentation_switch_preserves_paused_direct_transfer_started_before_switch() {
    run_direct_download_switch_resume(false, true);
}

#[test]
fn presentation_switch_preserves_direct_transfer_started_after_switch() {
    run_direct_download_switch_resume(true, false);
}

#[test]
fn presentation_switch_preserves_clipboard_upload_across_detach_resume_with_auto_sync_off() {
    use crate::workstation::files::open_and_hash_local_file;
    use std::io::Write;

    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let payload = b"wave20-switch-clipboard-upload".to_vec();
    let digest = fingerprint(&payload);
    let entry = nightjar_core::work_clipboard::FileEntry {
        share: 1,
        source: 77,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "switch-clip.txt".into(),
    };
    let expected1 = work_files::File {
        direction: FileDirection::Upload,
        share: 1,
        source: 77,
        version: 1,
        destination: 1,
        size: payload.len() as u64,
        sha256: digest,
    };
    let expected2 = expected1;
    let token1 = "switch_clip_up_tok_1".to_owned();
    let token2 = "switch_clip_up_tok_2".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let generation = 11u64;
    let write_access = ClipboardAccess {
        read: false,
        write: true,
        files_read: false,
        files_write: true,
    };

    let server_thread = std::thread::spawn(move || {
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x70);
        loop {
            let raw = t1.receive().expect("c1 clip frame");
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            match raw.get(5).copied() {
                Some(3 | 9) => {
                    t1.respond(|srv, raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token1_srv, generation, raw)?;
                        let (_ch, reply) = verified.clipboard([0x71; 16], write_access)?;
                        send_reply(send, &reply)
                    })
                    .expect("grant clip upload write route");
                }
                Some(7) => {
                    t1.respond(|srv, raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token1_srv, generation, raw)?;
                        let (_req, _ch, reply) = verified.file([0x72; 16], expected1, false)?;
                        send_reply(send, &reply)
                    })
                    .expect("verify clip upload kind7");
                    break;
                }
                _ => {
                    accept_input(&mut t1, &token1_srv, generation, [0x73; 16])
                        .expect("accept c1 input");
                }
            }
        }
        let _ = t1.receive();
        t1.close();

        let generation2 = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation2);
        let _ = accept_desktop(&mut t2, &token2_srv, generation2, 0x74);
        loop {
            let raw = t2.receive().expect("c2 clip frame");
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            match raw.get(5).copied() {
                Some(3 | 9) => {
                    t2.respond(|srv, raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token2_srv, generation2, raw)?;
                        let (_ch, reply) = verified.clipboard([0x75; 16], write_access)?;
                        send_reply(send, &reply)
                    })
                    .expect("grant reattached clip upload write route");
                }
                Some(8) => {
                    t2.respond(|srv, raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token2_srv, generation2, raw)?;
                        let (_req, _ch, reply) = verified.file([0x76; 16], expected2, true)?;
                        send_reply(send, &reply)
                    })
                    .expect("verify resumed clip upload kind8");
                    break;
                }
                _ => {
                    accept_input(&mut t2, &token2_srv, generation2, [0x77; 16])
                        .expect("accept c2 input");
                }
            }
        }
        let _ = t2.receive();
        t2.close();
    });

    let path = std::env::temp_dir().join(format!(
        "nightjar-work-switch-clip-ul-{}.bin",
        std::process::id()
    ));
    {
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&payload).unwrap();
    }
    let cancel = AtomicBool::new(false);
    let (handle, _, _) = open_and_hash_local_file(&path, &cancel).unwrap();
    let record = test_record(server_id.certificate_pem());
    let mut ticket1 = test_ticket();
    ticket1.attachment_token = token1;
    ticket1.work_port = port1;
    ticket1.scope = "desktop".into();
    ticket1.resume_binding = Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
    let rotated_binding = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let mut rt1 = connect(ticket1.clone(), &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt1, &mut sink);
    let initial_presentation = rt1.stamp().presentation;
    rt1.set_os_clipboard_sync(false, false);
    rt1.sync_file_grants(true, true);
    rt1.sync_clipboard_grant(write_access);
    poll_while(&mut rt1, &mut sink, |rt| !rt.clipboard_file_upload_ready());
    assert!(rt1.clipboard_file_upload_ready());
    let upload_id = rt1.start_clipboard_upload(&entry, handle).unwrap();
    poll_while(&mut rt1, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt1.pending_file.is_none());
    assert!(rt1.file_transfers[&upload_id].transfer.is_some());
    assert_eq!(rt1.active_transfer_id, Some(upload_id));
    assert!(!rt1.os_clipboard_sync_read && !rt1.os_clipboard_sync_write);

    let mut switched = ticket1.clone();
    switched.scope = "apps".into();
    switched.resume_binding = Some(rotated_binding.into());
    rt1.apply_confirmed_presentation_switch(PresentationMode::AppWindows, switched);
    assert_eq!(rt1.stamp().presentation, initial_presentation);
    assert!(rt1.file_transfers[&upload_id].transfer.is_some());
    let _ = rt1.handle_disconnect(&mut sink);
    let detached = rt1
        .into_detached_session()
        .expect("clipboard upload must survive detach after switch");
    assert_eq!(detached.transfers.len(), 1);
    assert_eq!(detached.presentation, initial_presentation);
    assert_eq!(detached.scope, "apps");
    assert_eq!(detached.resume_binding.as_deref(), Some(rotated_binding));

    let mut ticket2 = ticket1;
    ticket2.attachment_token = token2;
    ticket2.work_port = port2;
    ticket2.generation = generation + 1;
    ticket2.scope = "apps".into();
    ticket2.resume_binding = Some(rotated_binding.into());
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    assert_eq!(rt2.stamp().presentation, initial_presentation);
    drain_video_bind(&mut rt2, &mut sink);
    // Without the explicit write+files_write clipboard route, resume must refuse
    // with the localized clipboard refusal and leave the resumable handle intact.
    let refused = rt2
        .resume_file_transfer(upload_id, true)
        .expect_err("clipboard route must be ready before consuming transfer");
    assert!(refused.contains("To send clipboard files"), "{refused}");
    assert!(rt2.file_transfers[&upload_id].transfer.is_some());
    assert_eq!(
        rt2.file_transfers[&upload_id].status,
        TransferStatus::PausedResumable
    );
    rt2.set_os_clipboard_sync(false, false);
    rt2.sync_file_grants(true, true);
    rt2.sync_clipboard_grant(write_access);
    poll_while(&mut rt2, &mut sink, |rt| !rt.clipboard_file_upload_ready());
    assert!(rt2.clipboard_file_upload_ready());
    assert!(!rt2.os_clipboard_sync_read && !rt2.os_clipboard_sync_write);
    rt2.resume_file_transfer(upload_id, true).unwrap();
    poll_while(&mut rt2, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt2.pending_file.is_none());
    assert!(rt2.file_transfers[&upload_id].transfer.is_some());
    assert_eq!(rt2.active_transfer_id, Some(upload_id));
    let _ = rt2.handle_disconnect(&mut sink);
    let _ = std::fs::remove_file(&path);
    server_thread.join().unwrap();
}

fn run_clipboard_download_switch_resume(start_after_switch: bool, fail_begin_resume: bool) {
    use nightjar_core::work_clipboard::Item;
    use nightjar_core::work_connection::Service;
    use std::time::Duration;

    let (server_id, client_id) = test_peer_identities();
    let server1 = bind_loopback(&server_id, &client_id);
    let server2 = bind_loopback(&server_id, &client_id);
    let port1 = server1.port();
    let port2 = server2.port();
    let payload = b"wave20-switch-clipboard-download".to_vec();
    let digest = fingerprint(&payload);
    let entry = FileEntry {
        share: 1,
        source: 101,
        version: 2,
        size: payload.len() as u64,
        sha256: digest,
        name: "switch-download.bin".into(),
    };
    let expected1 = work_files::File {
        direction: FileDirection::Download,
        share: 1,
        source: 101,
        version: 2,
        destination: 101,
        size: payload.len() as u64,
        sha256: digest,
    };
    let expected2 = expected1;
    let token1 = "switch_clip_dl_tok_1".to_owned();
    let token2 = "switch_clip_dl_tok_2".to_owned();
    let token1_srv = token1.clone();
    let token2_srv = token2.clone();
    let generation = 11u64;
    let read_access = ClipboardAccess {
        read: true,
        write: false,
        files_read: true,
        files_write: false,
    };
    let server2_saw_kind8 = Arc::new(AtomicBool::new(false));
    let server2_saw_kind8_srv = Arc::clone(&server2_saw_kind8);

    let server_thread = std::thread::spawn(move || {
        let mut t1 = accept(server1, &token1_srv, generation);
        let _ = accept_desktop(&mut t1, &token1_srv, generation, 0x78);
        let mut clip_ch = None;
        let mut pending_entry = Some(entry);
        let mut offer_sent = false;
        loop {
            let raw = t1.receive().expect("c1 frame");
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&7) {
                t1.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, raw)?;
                    let (_req, _ch, reply) = verified.file([0x79; 16], expected1, false)?;
                    send_reply(send, &reply)
                })
                .expect("verify clip download kind7");
                break;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                t1.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token1_srv, generation, raw)?;
                    let (ch, reply) = verified.clipboard([0x7A; 16], read_access)?;
                    clip_ch = Some(ch);
                    send_reply(send, &reply)
                })
                .expect("grant clip download read route");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t1, &token1_srv, generation, [0x7B; 16])
                    .expect("accept c1 input");
            }
            if !offer_sent && let Some(channel) = clip_ch.as_mut() {
                offer_sent = true;
                let route = t1
                    .route(Service::Clipboard)
                    .cloned()
                    .expect("bound clipboard route");
                let record = channel
                    .seal(&Item::Files(vec![pending_entry.take().unwrap()]))
                    .expect("seal file offer");
                if route.interleaved() {
                    let ticket = t1.queue_clipboard(&route, record).unwrap();
                    while !t1.flush_clipboard(&route, &ticket).unwrap() {}
                } else {
                    t1.send(&record).expect("send file offer");
                }
            }
        }
        let _ = t1.receive();
        t1.close();

        let generation2 = generation + 1;
        let mut t2 = accept(server2, &token2_srv, generation2);
        let _ = accept_desktop(&mut t2, &token2_srv, generation2, 0x7C);
        while let Ok(raw) = t2.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&8) {
                server2_saw_kind8_srv.store(true, std::sync::atomic::Ordering::SeqCst);
                t2.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token2_srv, generation2, raw)?;
                    let (_req, _ch, reply) = verified.file([0x7D; 16], expected2, true)?;
                    send_reply(send, &reply)
                })
                .expect("verify clip download kind8");
            } else if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                t2.respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token2_srv, generation2, raw)?;
                    let (_ch, reply) = verified.clipboard([0x7E; 16], read_access)?;
                    send_reply(send, &reply)
                })
                .expect("grant reattached clip download read route");
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut t2, &token2_srv, generation2, [0x7F; 16])
                    .expect("accept c2 input");
            }
        }
        t2.close();
    });

    let record = test_record(server_id.certificate_pem());
    let mut ticket1 = test_ticket();
    ticket1.attachment_token = token1;
    ticket1.work_port = port1;
    ticket1.scope = "desktop".into();
    ticket1.resume_binding = Some("cccccccccccccccccccccccccccccccc".into());
    let rotated_binding = "dddddddddddddddddddddddddddddddd";
    let mut rt1 = connect(ticket1.clone(), &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt1, &mut sink);
    let initial_presentation = rt1.stamp().presentation;
    let mut switched = ticket1.clone();
    switched.scope = "apps".into();
    switched.resume_binding = Some(rotated_binding.into());
    if start_after_switch {
        rt1.apply_confirmed_presentation_switch(PresentationMode::AppWindows, switched.clone());
    }
    rt1.set_os_clipboard_sync(false, false);
    rt1.sync_file_grants(true, true);
    rt1.sync_clipboard_grant(read_access);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !(rt1.clipboard_file_download_ready()
            && !rt1.media_clipboard().pending_file_offers().is_empty())
    {
        let _ = rt1.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt1.clipboard_file_download_ready());
    let offer = rt1.media_clipboard().pending_file_offers()[0].clone();
    let dl_id = rt1.start_clipboard_download(&offer, None).unwrap();
    poll_while(&mut rt1, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt1.pending_file.is_none());
    assert!(rt1.file_transfers[&dl_id].transfer.is_some());
    let staging_path = rt1.file_transfers[&dl_id]
        .staging_path
        .clone()
        .expect("download staging path retained");
    assert!(staging_path.exists());
    assert!(rt1.file_transfers[&dl_id].staging_reservation.is_some());
    assert_eq!(rt1.active_transfer_id, Some(dl_id));
    if !start_after_switch {
        rt1.apply_confirmed_presentation_switch(PresentationMode::AppWindows, switched);
    }
    assert_eq!(rt1.stamp().presentation, initial_presentation);
    assert!(rt1.file_transfers[&dl_id].transfer.is_some());
    let _ = rt1.handle_disconnect(&mut sink);
    let detached = rt1
        .into_detached_session()
        .expect("clipboard download must survive detach after switch");
    assert_eq!(detached.transfers.len(), 1);
    assert_eq!(detached.presentation, initial_presentation);
    assert_eq!(detached.scope, "apps");
    assert_eq!(detached.resume_binding.as_deref(), Some(rotated_binding));

    let mut ticket2 = ticket1;
    ticket2.attachment_token = token2;
    ticket2.work_port = port2;
    ticket2.generation = generation + 1;
    ticket2.scope = "apps".into();
    ticket2.resume_binding = Some(rotated_binding.into());
    let (mut rt2, resumed) = reattach(detached, ticket2, &record, &client_id).unwrap();
    assert!(resumed);
    assert_eq!(rt2.stamp().presentation, initial_presentation);
    drain_video_bind(&mut rt2, &mut sink);
    let refused = rt2
        .resume_file_transfer(dl_id, true)
        .expect_err("clipboard route must be ready before consuming transfer");
    assert!(refused.contains("To receive clipboard files"), "{refused}");
    assert!(rt2.file_transfers[&dl_id].transfer.is_some());
    assert_eq!(
        rt2.file_transfers[&dl_id].status,
        TransferStatus::PausedResumable
    );
    rt2.set_os_clipboard_sync(false, false);
    rt2.sync_file_grants(true, true);
    rt2.sync_clipboard_grant(read_access);
    poll_while(&mut rt2, &mut sink, |rt| {
        !rt.clipboard_file_download_ready()
    });
    assert!(rt2.clipboard_file_download_ready());
    assert!(!rt2.os_clipboard_sync_read && !rt2.os_clipboard_sync_write);
    if fail_begin_resume {
        let err = rt2
            .resume_file_transfer(dl_id, true)
            .expect_err("begin_resume_file failure must be surfaced");
        assert_eq!(err, en("Resume negotiation was refused."));
        let managed = &rt2.file_transfers[&dl_id];
        assert!(managed.transfer.is_none());
        assert!(managed.staging_reservation.is_none());
        assert!(managed.staging_path.is_none());
        assert_eq!(managed.status, TransferStatus::FailedIntegrity);
        assert_eq!(
            managed.detail.as_deref(),
            Some(en("Resume negotiation was refused."))
        );
        assert_eq!(rt2.active_transfer_id, None);
        assert!(rt2.pending_file.is_none());
        assert!(
            !staging_path.exists(),
            "failed resume must remove staging file"
        );
        let retry = rt2
            .resume_file_transfer(dl_id, true)
            .expect_err("failed transfer must not remain stuck retryable");
        assert_eq!(retry, en("This transfer can no longer be resumed."));
        let _ = rt2.handle_disconnect(&mut sink);
        server_thread.join().unwrap();
        assert!(
            !server2_saw_kind8.load(std::sync::atomic::Ordering::SeqCst),
            "failed begin_resume_file must not transmit RWBN kind 8"
        );
        return;
    }
    rt2.set_capabilities(WorkstationCapabilities {
        files_download: true,
        ..Default::default()
    });
    rt2.resume_file_transfer(dl_id, true).unwrap();
    poll_while(&mut rt2, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt2.pending_file.is_none());
    assert!(rt2.file_transfers[&dl_id].transfer.is_some());
    assert_eq!(rt2.active_transfer_id, Some(dl_id));
    let _ = rt2.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
    assert!(server2_saw_kind8.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn presentation_switch_preserves_clipboard_download_started_after_switch() {
    run_clipboard_download_switch_resume(true, false);
}

#[test]
fn clipboard_download_resume_begin_failure_cleans_staging_reservation_and_slot() {
    run_clipboard_download_switch_resume(false, true);
}

#[test]
fn presentation_switch_keeps_stable_presentation_and_latest_continuity_tuple() {
    let client = test_client_identity();
    let host = test_server_identity();
    let record = test_record(host.certificate_pem());
    let mut ticket = test_ticket();
    ticket.scope = "desktop".into();
    ticket.resume_binding = Some("11111111111111111111111111111111".into());
    let mut runtime = WorkSessionRuntime::open_from_ticket(
        1,
        ticket.clone(),
        &record,
        &client,
        FakeWindowBackend::default(),
    )
    .unwrap();
    let initial_presentation = runtime.stamp().presentation;
    assert_eq!(initial_presentation.raw(), parse_presentation_id("desktop"));

    let rotated = "22222222222222222222222222222222";
    let mut switched = ticket.clone();
    switched.scope = "apps".into();
    switched.resume_binding = Some(rotated.into());
    for invalid in [ticket.resume_binding.clone(), None] {
        let mut bad = switched.clone();
        bad.resume_binding = invalid;
        runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
        assert_eq!(runtime.ticket(), &ticket);
    }
    let mut bad = switched.clone();
    bad.work_port += 1;
    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
    assert_eq!(runtime.ticket(), &ticket);
    let mut bad = switched.clone();
    bad.scope = "released".into();
    runtime.apply_confirmed_presentation_switch(PresentationMode::Desktop, bad);
    assert_eq!(runtime.ticket(), &ticket);
    assert!(
        runtime.accepts_presentation_switch(
            PresentationMode::SingleMonitor { display_id: 1 },
            &ticket,
        )
    );
    // Wrong scope, malformed binding, role, generation and token are rejected before mutation.
    let mut bad = switched.clone();
    bad.scope = "desktop".into();
    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
    assert_eq!(runtime.ticket().scope, "desktop");
    assert_eq!(runtime.windows().presentation(), PresentationMode::Desktop);
    let mut bad = switched.clone();
    bad.resume_binding = Some("3333333333333333333333333333333Z".into());
    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
    assert_eq!(runtime.ticket().scope, "desktop");
    let mut bad = switched.clone();
    bad.role = WireRole::Viewer;
    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
    assert_eq!(runtime.ticket().scope, "desktop");
    let mut bad = switched.clone();
    bad.generation += 1;
    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
    assert_eq!(runtime.ticket().scope, "desktop");
    let mut bad = switched.clone();
    bad.attachment_token = "other_tok".into();
    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, bad);
    assert_eq!(runtime.ticket().scope, "desktop");
    assert_eq!(runtime.stamp().presentation, initial_presentation);

    runtime.apply_confirmed_presentation_switch(PresentationMode::AppWindows, switched);
    assert_eq!(
        runtime.stamp().presentation,
        initial_presentation,
        "local PresentationId stays stable across Apps<->Desktop switch"
    );
    assert_eq!(runtime.ticket().scope, "apps");
    assert_eq!(runtime.ticket().resume_binding.as_deref(), Some(rotated));
    assert_eq!(runtime.endpoint().scope_label, "apps");
    assert_eq!(
        runtime.windows().presentation(),
        PresentationMode::AppWindows
    );

    runtime.handle_disconnect(&mut NoopVideoSink::default());
    let mut saved = runtime
        .into_detached_session()
        .expect("controller session detaches cleanly");
    assert_eq!(saved.presentation, initial_presentation);
    assert_eq!(saved.scope, "apps");
    assert_eq!(saved.resume_binding.as_deref(), Some(rotated));
    assert!(saved.retired_token(&ticket));
    assert_eq!(saved.generation, 11);

    let mut valid = ticket.clone();
    valid.attachment_token = "new_ticket_token_after_switch".into();
    valid.generation = 12;
    valid.scope = "apps".into();
    valid.resume_binding = Some(rotated.into());
    assert!(!saved.retired_token(&valid));
    assert!(saved.matches_owner(&valid));

    // Latest authenticated scope and rotated binding are required.
    let mut wrong_scope = valid.clone();
    wrong_scope.scope = "desktop".into();
    assert!(!saved.matches_owner(&wrong_scope));
    let mut stale_binding = valid.clone();
    stale_binding.resume_binding = ticket.resume_binding.clone();
    assert!(!saved.matches_owner(&stale_binding));
    for malformed in [
        "",
        "2222",
        "00000000000000000000000000000000",
        "2222222222222222222222222222222Z",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let mut malformed_next = valid.clone();
        malformed_next.resume_binding = Some(malformed.into());
        assert!(!saved.matches_owner(&malformed_next), "{malformed}");
        let previous = saved.resume_binding.replace(malformed.into());
        assert!(!saved.matches_owner(&malformed_next), "stored {malformed}");
        saved.resume_binding = previous;
    }
    let mut viewer = valid.clone();
    viewer.role = WireRole::Viewer;
    assert!(!saved.matches_owner(&viewer));
    for generation in [10, 13, u64::MAX] {
        let mut fenced = valid.clone();
        fenced.generation = generation;
        assert!(!saved.matches_owner(&fenced), "generation {generation}");
    }
    // A detached session reuses the same local presentation identity on authorized reattach.
    let mut same_generation = valid.clone();
    same_generation.generation = 11;
    assert!(saved.matches_owner(&same_generation));

    // Reused retired attachment token still fails loudly before any transport dial.
    let mut reused = valid;
    reused.attachment_token = ticket.attachment_token.clone();
    let err = reattach(saved, reused, &record, &client)
        .err()
        .expect("retired token must be rejected");
    assert!(
        err.contains("previous workstation connection expired"),
        "{err}"
    );
}

#[test]
fn detached_resume_keeps_selection_history_without_a_transfer_and_rejects_retired_authority() {
    let client = test_client_identity();
    let host = test_server_identity();
    let record = test_record(host.certificate_pem());
    let ticket = test_ticket();
    let mut runtime = WorkSessionRuntime::open_from_ticket(
        1,
        ticket.clone(),
        &record,
        &client,
        FakeWindowBackend::default(),
    )
    .unwrap();
    let stamp = runtime.stamp();
    runtime.handle_disconnect(&mut NoopVideoSink::default());
    let mut saved = runtime.into_detached_session().unwrap();
    assert!(saved.transfers.is_empty());
    let session = saved.controller.session();
    assert_eq!(session.phase(), Phase::Detached);
    assert!(session.selection_revision() > stamp.selection_revision);
    assert!(session.generation().is_none() && session.snapshot().presented.is_none());
    assert!(saved.controller.snapshot().is_none());
    assert!(saved.same_pairing(1, &record, &client));
    assert!(!saved.same_pairing(2, &record, &client));
    assert!(!saved.same_pairing(1, &record, &host));
    let mut other = record.clone();
    other.unique_id.push('2');
    assert!(!saved.same_pairing(1, &other, &client));

    let mut next = ticket.clone();
    next.attachment_token = "new_owner_ticket".into();
    let compatible = |ticket: &AttachmentTicket| saved.matches_owner(ticket);
    assert!(compatible(&next));
    next.resume_binding = Some("b59e25a0250d4c6997dc645da1169197".into());
    assert!(!compatible(&next));
    next.resume_binding = None;
    assert!(!compatible(&next));
    next.resume_binding.clone_from(&ticket.resume_binding);
    next.generation += 1;
    assert!(compatible(&next));
    for generation in [ticket.generation - 1, ticket.generation + 2, u64::MAX] {
        assert!(!saved.permits_generation(generation));
    }
    next.role = WireRole::Viewer;
    assert!(!compatible(&next));
    next.role = WireRole::Control;
    next.scope = "apps".into();
    assert!(!compatible(&next));

    next.scope.clone_from(&ticket.scope);
    for invalid in [
        "",
        "a",
        "00000000000000000000000000000000",
        "FEE1471200C4413891D90E8C64980B17",
        "fee1471200c4413891d90e8c64980b1z",
    ] {
        saved.resume_binding = Some(invalid.into());
        next.resume_binding.clone_from(&saved.resume_binding);
        assert!(!saved.matches_owner(&next));
    }
    saved.resume_binding = None;
    next.resume_binding = None;
    assert!(!saved.matches_owner(&next));
    next.generation = ticket.generation;
    assert!(saved.matches_owner(&next));
    next.resume_binding.clone_from(&ticket.resume_binding);
    assert!(!saved.matches_owner(&next));

    let result = reattach(saved, ticket, &record, &client);
    assert_eq!(
        result.err().as_deref(),
        Some(en(
            "The previous workstation connection expired. Reconnect to continue."
        ))
    );
}

#[test]
fn reattach_discards_detached_session_on_host_cert_generation_or_role_mismatch() {
    use crate::workstation::files::sha256_to_hex;
    use std::time::Duration;

    let server_id_a = test_server_identity();
    let server_id_b = test_other_identity();
    let client_id = test_client_identity();
    let srv_a = bind_loopback(&server_id_a, &client_id);
    let srv_b = bind_loopback(&server_id_b, &client_id);
    let port_a = srv_a.port();
    let port_b = srv_b.port();

    let payload = b"secret-host-a-file".to_vec();
    let sha = fingerprint(&payload);
    let dl_file = work_files::File {
        direction: FileDirection::Download,
        share: 1,
        source: 2,
        version: 1,
        destination: 2,
        size: payload.len() as u64,
        sha256: sha,
    };
    let t_a = std::thread::spawn(move || {
        let mut tr = srv_a
            .accept_transport("tok_a", 11, Duration::from_secs(5))
            .unwrap();
        let _ = server_accept_video_bind(
            &mut tr,
            "tok_a",
            11,
            [0x81; 16],
            &[sample_video_track(10, 1280, 720)],
        );
        loop {
            let raw = tr.receive().unwrap();
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                tr.respond(|s, r, send| -> Result<(), WireError> {
                    let v = s.receive("tok_a", 11, r)?;
                    let (_, _, reply) = v.direct_file([0x82; 16], dl_file, 1)?;
                    send_reply(send, &reply)
                })
                .unwrap();
                break;
            } else if raw.starts_with(b"RWBN") {
                tr.respond(|s, r, send| -> Result<(), WireError> {
                    let v = s.receive("tok_a", 11, r)?;
                    let (_, reply) = v.input([0x83; 16])?;
                    send_reply(send, &reply)
                })
                .unwrap();
            }
        }
        let _ = tr.receive();
        tr.close();
    });
    let t_b = std::thread::spawn(move || {
        let mut tr = srv_b
            .accept_transport("tok_b", 11, Duration::from_secs(5))
            .unwrap();
        let _ = server_accept_video_bind(
            &mut tr,
            "tok_b",
            11,
            [0x84; 16],
            &[sample_video_track(10, 1280, 720)],
        );
        let _ = tr.receive();
        tr.close();
    });

    let rec_a = test_record(server_id_a.certificate_pem());
    let ticket_a = test_ticket_with("tok_a", port_a);
    let mut rt_a = connect(ticket_a, &rec_a, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt_a, &mut sink);
    poll_while(&mut rt_a, &mut sink, |rt| !rt.has_input_route());
    rt_a.set_capabilities(WorkstationCapabilities {
        files_download: true,
        ..Default::default()
    });
    let stat = FileEntrySummary {
        entry_id: 2,
        name: "host-a-only.bin".into(),
        is_dir: false,
        size: payload.len() as u64,
        version: 1,
        modified_unix_ms: 0,
        sha256: Some(sha256_to_hex(&sha)),
    };
    let _ = rt_a.start_direct_download(1, &stat, 1, None).unwrap();
    poll_while(&mut rt_a, &mut sink, |rt| rt.pending_file.is_some());
    let _ = rt_a.handle_disconnect(&mut sink);
    let detached = rt_a.into_detached_session().expect("detached host A");
    assert_eq!(detached.transfers.len(), 1);

    // Attempt reattach against a host with a DIFFERENT pinned certificate -> MUST discard detached transfers!
    let rec_b = test_record(server_id_b.certificate_pem());
    let ticket_b = test_ticket_with("tok_b", port_b);
    let (mut rt_b, resumed) = reattach(detached, ticket_b, &rec_b, &client_id).unwrap();
    assert!(!resumed);
    drain_video_bind(&mut rt_b, &mut sink);
    assert!(
        rt_b.file_transfer_snapshots().is_empty(),
        "mismatched host cert must discard Host A's detached transfers"
    );
    let _ = rt_b.handle_disconnect(&mut sink);
    t_a.join().unwrap();
    t_b.join().unwrap();
}

#[test]
fn soft_teardown_clears_input_route_and_clipboard_revocation_renegotiates() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let server_thread = std::thread::spawn(move || {
        let mut tr = accept(server, &token, generation);
        let _ = accept_desktop(&mut tr, &token, generation, 0x90);
        let mut input_binds = 0u32;
        let mut clip_binds = 0u32;
        while input_binds < 2 || clip_binds < 2 {
            let raw = tr.receive().expect("frame");
            if raw.starts_with(b"RWST") {
                continue;
            }
            let kind = raw.get(5).copied();
            tr.respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, req_raw)?;
                match kind {
                    Some(3 | 9) => {
                        clip_binds += 1;
                        let access = if clip_binds == 1 {
                            TEXT
                        } else {
                            TEXT_READ_ONLY
                        };
                        let (_ch, reply) =
                            verified.clipboard([0x90 + clip_binds as u8; 16], access)?;
                        send_reply(send, &reply)?;
                    }
                    Some(5 | 6) => {
                        let (_streams, reply) = verified.video(
                            [0xB1; 16],
                            &[sample_video_track(10, 1280, 720)],
                            &[],
                            None,
                        )?;
                        send_reply(send, &reply)?;
                    }
                    _ => {
                        input_binds += 1;
                        let (_ch, reply) = verified.input([0xA0 + input_binds as u8; 16])?;
                        send_reply(send, &reply)?;
                    }
                }
                Ok(())
            })
            .expect("respond");
        }
        tr.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    let app = sample_surface(10, SurfaceKind::Application, None);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert!(rt.has_input_route());

    // Bind read+write clipboard first.
    rt.sync_clipboard_grant(TEXT);
    poll_while(&mut rt, &mut sink, |rt| rt.routes.clipboard.is_none());
    assert!(rt.routes.clipboard.is_some());

    // H5: Revoking ONLY write (read stays true) MUST immediately retire old route & renegotiate read-only!
    rt.sync_clipboard_grant(TEXT_READ_ONLY);
    assert!(
        rt.routes.clipboard.is_none(),
        "directional revocation must immediately retire old clipboard route"
    );
    poll_while(&mut rt, &mut sink, |rt| rt.routes.clipboard.is_none());
    assert!(rt.routes.clipboard.is_some());

    // H2: Soft teardown clears routes.input so refocusing the SAME surface cleanly rebinds!
    let _ = rt.handle_focus_loss(&mut sink);
    assert!(
        !rt.has_input_route(),
        "soft teardown must clear retired input route"
    );
    rt.handle_window_focus(app.key);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert!(
        rt.has_input_route(),
        "refocusing the same window after soft teardown must rebind Service::Input"
    );

    server_thread.join().unwrap();
}

#[test]
fn wheel_and_pen_drop_on_surface_mismatch_and_windowless_proximity_out_lifts() {
    let id = test_client_identity();
    let record = test_record(id.certificate_pem());
    let ticket = test_ticket();
    let mut rt =
        WorkSessionRuntime::open_from_ticket(1, ticket, &record, &id, FakeWindowBackend::default())
            .unwrap();
    let mut sink = NoopVideoSink::default();
    let app_a = sample_surface(10, SurfaceKind::Application, None);
    let app_b = sample_surface(20, SurfaceKind::Application, None);
    rt.switch_presentation(PresentationMode::AppWindows);
    rt.reconcile_snapshot(
        SurfaceSnapshot {
            stamp: rt.stamp(),
            revision: 1,
            surfaces: vec![app_a, app_b],
            focused: Some(app_a.key),
        },
        &mut sink,
    )
    .unwrap();
    rt.set_capabilities(WorkstationCapabilities {
        wheel_input: true,
        pen_input: true,
        ..Default::default()
    });
    rt.sync_peripheral_grants(false, false, true);

    // H3: Wheel targeting unfocused surface B must be dropped; focused surface A succeeds.
    assert_eq!(
        rt.handle_sdl_wheel(app_b.key, 640.0, 360.0, 0.0, -1.0, false),
        0
    );
    assert_eq!(
        rt.handle_sdl_wheel(app_a.key, 640.0, 360.0, 0.0, -1.0, false),
        1
    );

    // H3: Pen targeting unfocused surface B is dropped; focused surface A succeeds.
    // SAFETY: `SDL_Event` is a C union; zero-initializing and setting `ptouch` fields is sound.
    let mut pen_down: SDL_Event = unsafe { std::mem::zeroed() };
    pen_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
    pen_down.ptouch.windowID = SDL_WindowID(1);
    pen_down.ptouch.which = SDL_PenID(7);
    pen_down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
    pen_down.ptouch.x = 300.0;
    pen_down.ptouch.y = 200.0;
    pen_down.ptouch.down = true;
    assert!(!rt.handle_sdl_pen(app_b.key, &pen_down));
    assert!(rt.handle_sdl_pen(app_a.key, &pen_down));
    assert!(rt.media_input().has_active_pen());

    // H3: Windowless PEN_PROXIMITY_OUT (`windowID == 0`) lifts cleanly using last valid coordinates!
    // SAFETY: `SDL_Event` is a C union; zero-initializing and setting `pproximity` fields is sound.
    let mut prox_out: SDL_Event = unsafe { std::mem::zeroed() };
    prox_out.pproximity.r#type = SDL_EVENT_PEN_PROXIMITY_OUT;
    prox_out.pproximity.windowID = SDL_WindowID(0);
    prox_out.pproximity.which = SDL_PenID(7);
    assert!(rt.handle_sdl_pen_proximity_out(&prox_out));
    assert!(!rt.media_input().has_active_pen());

    // H8: Resize/minimize update local state only and never fail or queue wire actions.
    rt.handle_window_resize(app_a.key, 1920, 1080);
    rt.handle_window_minimize(app_a.key);
    assert!(rt.windows().descriptor(app_a.key).unwrap().minimized);
    assert_eq!(rt.handle_window_close(app_a.key), None);
}

#[test]
fn h1_transport_loss_and_video_topology_removal_release_gui_textures_strictly_before_destroy_renderer()
 {
    use std::sync::Mutex;
    use std::time::Duration;

    struct OrderedLogBackend {
        inner: FakeWindowBackend,
        events: Arc<Mutex<Vec<String>>>,
    }
    impl NativeWindowBackend for OrderedLogBackend {
        fn create_window(
            &mut self,
            desc: &crate::workstation::windows::SurfaceWindowDescriptor,
            parent: Option<NativeWindowId>,
        ) -> Result<NativeWindowId, String> {
            self.inner.create_window(desc, parent)
        }
        fn update_window(
            &mut self,
            handle: NativeWindowId,
            desc: &crate::workstation::windows::SurfaceWindowDescriptor,
        ) {
            self.inner.update_window(handle, desc);
        }
        fn set_parent(&mut self, handle: NativeWindowId, parent: Option<NativeWindowId>) {
            self.inner.set_parent(handle, parent);
        }
        fn destroy_window(&mut self, handle: NativeWindowId) {
            self.events
                .lock()
                .unwrap()
                .push(format!("destroy_renderer:{}", handle.0));
            self.inner.destroy_window(handle);
        }
        fn set_visible(&mut self, handle: NativeWindowId, visible: bool) {
            self.inner.set_visible(handle, visible);
        }
        fn set_title(&mut self, handle: NativeWindowId, title: &str) {
            self.inner.set_title(handle, title);
        }
        fn focus_window(&mut self, handle: NativeWindowId) {
            self.inner.focus_window(handle);
        }
        fn clear_window_frame(&mut self, handle: NativeWindowId) {
            self.events
                .lock()
                .unwrap()
                .push(format!("clear_frame:{}", handle.0));
            self.inner.clear_window_frame(handle);
        }
    }

    let (server_id, client_id) = test_peer_identities();
    let server = bind_loopback(&server_id, &client_id);
    let port = server.port();
    let mut ticket = test_ticket_on(port);
    ticket.scope = "desktop".into();
    let record = test_record(server_id.certificate_pem());
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let (close_tx, close_rx) = std::sync::mpsc::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        // 1. Initial 2-surface video layout: windows 10 and 20.
        let _ = server_accept_video_bind(
            &mut transport,
            &token,
            generation,
            [0x61; 16],
            &[
                sample_video_track(10, 1280, 720),
                sample_video_track(20, 1280, 720),
            ],
        );
        // 2. Renegotiation removes window 20 (skip any RWST/RWBN input traffic before kind 5/6).
        loop {
            let raw = transport.receive().expect("renegotiate video");
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let mut track10_v2 = sample_video_track(10, 1280, 720);
                        track10_v2.incarnation = 2;
                        let (_v, reply) = verified.video([0x62; 16], &[track10_v2], &[], None)?;
                        send_reply(send, &reply)
                    })
                    .expect("video topology removal reply");
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        // 3. Wait for signal, then abruptly close TLS transport (transport loss!).
        let _ = close_rx.recv();
        transport.close();
    });

    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let backend = OrderedLogBackend {
        inner: FakeWindowBackend::default(),
        events: Arc::clone(&log),
    };
    let mut rt =
        WorkSessionRuntime::connect_from_ticket(1, ticket, &record, &client_id, backend).unwrap();
    let mut sink = NoopVideoSink::default();

    // Wait for initial 2-surface layout (windows 10 and 20).
    poll_while(&mut rt, &mut sink, |rt| rt.windows().surface_count() < 2);
    assert_eq!(rt.windows().surface_count(), 2);

    let key_20 = rt
        .windows()
        .surface_keys()
        .into_iter()
        .find(|k| k.window.raw() == 20)
        .expect("window 20 present");
    let key_10 = rt
        .windows()
        .surface_keys()
        .into_iter()
        .find(|k| k.window.raw() == 10)
        .expect("window 10 present");
    let handle_20 = rt.windows().handle_for(key_20).unwrap();
    let handle_10 = rt.windows().handle_for(key_10).unwrap();

    // Part A: Video topology removal destroys toolbar window 20 — GUI textures MUST be
    // released STRICTLY BEFORE `destroy_renderer:<handle_20>`!
    let mut toolbar_window = Some(handle_20);
    rt.request_video_renegotiation();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && rt.windows().surface_count() != 1 {
        let log_ref = Arc::clone(&log);
        let _ = rt.poll_channels_or_teardown_with_hook(&mut sink, |destroying| {
            if let Some(tb) = toolbar_window
                && destroying.contains(&tb)
            {
                log_ref
                    .lock()
                    .unwrap()
                    .push(format!("gui_release_renderer:{}", tb.0));
                toolbar_window = None;
            }
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.windows().surface_count(), 1);
    assert!(toolbar_window.is_none());
    {
        let events = log.lock().unwrap();
        let gui_idx = events
            .iter()
            .position(|e| e == &format!("gui_release_renderer:{}", handle_20.0))
            .expect("gui textures released before topology removal");
        let destroy_idx = events
            .iter()
            .position(|e| e == &format!("destroy_renderer:{}", handle_20.0))
            .expect("window 20 destroyed");
        assert!(
            gui_idx < destroy_idx,
            "H1 violation on topology removal: GUI release ({gui_idx}) must happen BEFORE destroy ({destroy_idx}): {events:?}"
        );
    }

    // Part B: Transport loss destroys remaining toolbar window 10 (incarnation 2) — GUI
    // textures MUST be released STRICTLY BEFORE `destroy_renderer:<handle_10_v2>`!
    log.lock().unwrap().clear();
    let key_10_v2 = rt
        .windows()
        .surface_keys()
        .into_iter()
        .find(|k| k.window.raw() == 10)
        .expect("remaining window 10 present");
    let handle_10_v2 = rt.windows().handle_for(key_10_v2).unwrap();
    let _ = (key_10, handle_10);
    toolbar_window = Some(handle_10_v2);
    let _ = close_tx.send(());
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut torn_down = None;
    while Instant::now() < deadline && torn_down.is_none() {
        let log_ref = Arc::clone(&log);
        match rt.poll_channels_or_teardown_with_hook(&mut sink, |destroying| {
            if let Some(tb) = toolbar_window
                && destroying.contains(&tb)
            {
                log_ref
                    .lock()
                    .unwrap()
                    .push(format!("gui_release_renderer:{}", tb.0));
                toolbar_window = None;
            }
        }) {
            Err(report) => torn_down = Some(report),
            Ok(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let report = torn_down.expect("transport loss teardown");
    assert_eq!(report.reason, TeardownReason::ConnectionLost);
    assert!(report.windows_destroyed);
    assert!(toolbar_window.is_none());
    {
        let events = log.lock().unwrap();
        let gui_idx = events
            .iter()
            .position(|e| e == &format!("gui_release_renderer:{}", handle_10_v2.0))
            .expect("gui textures released before transport loss destroy");
        let destroy_idx = events
            .iter()
            .position(|e| e == &format!("destroy_renderer:{}", handle_10_v2.0))
            .expect("window 10 destroyed on transport loss");
        assert!(
            gui_idx < destroy_idx,
            "H1 violation on transport loss: GUI release ({gui_idx}) must happen BEFORE destroy ({destroy_idx}): {events:?}"
        );
    }

    server_thread.join().unwrap();
}

#[test]
fn h2_soft_teardown_blocks_channel_reopening_across_polls_and_rejects_late_input_bind() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let reopens_during_suspend = Arc::new(AtomicUsize::new(0));
    let reopens_srv = Arc::clone(&reopens_during_suspend);
    let saw_late_input_stop = Arc::new(AtomicBool::new(false));
    let saw_late_stop_srv = Arc::clone(&saw_late_input_stop);
    let (phase_tx, phase_rx) = std::sync::mpsc::channel::<&'static str>();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x70);

        // 1. Bind initial playback, mic, clipboard, and input routes.
        let mut bound_count = 0usize;
        while bound_count < 4 {
            let raw = transport.receive().expect("initial bind");
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            let kind = raw.get(5).copied();
            transport
                .respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, req_raw)?;
                    let reply = match kind {
                        Some(1 | 2) => verified.audio([0x71; 16])?.1,
                        Some(3 | 9) => verified.clipboard([0x72; 16], TEXT)?.1,
                        _ => verified.input([0x73; 16])?.1,
                    };
                    send_reply(send, &reply)
                })
                .expect("accept initial bind");
            bound_count += 1;
        }

        // 2. Client enters soft teardown (focus loss), polls 10 times (MUST send ZERO RWBN!),
        //    then refocuses (`begin_input`) and immediately blurs before we reply!
        //    Track whether any RWBN arrives before the client signals `"refocus-now"`.
        let refocus_ready = Arc::new(AtomicBool::new(false));
        let _ = refocus_ready;
        let _ = phase_rx.recv(); // "check-suspended"

        // 3. Receive stops from soft_teardown; once `"refocus-started"` has not arrived yet,
        //    any RWBN counts as an illegal reopen during soft suspend!
        let mut refocused = false;
        loop {
            let raw = transport.receive().expect("stop or refocus input bind");
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") {
                // Check if the client has already entered the refocus step; if not, it reopened early!
                if !refocused {
                    if phase_rx.try_recv().is_ok() {
                        refocused = true;
                    } else {
                        reopens_srv.fetch_add(1, Ordering::SeqCst);
                    }
                }
                if raw.get(5) == Some(&4) {
                    let _ = phase_rx.recv(); // "send-late-accept"
                    accept_input(&mut transport, &token, generation, [0x74; 16])
                        .expect("send late input accept");
                    break;
                } else if matches!(raw.get(5), Some(5 | 6)) {
                    let track = sample_video_track(10, 1280, 720);
                    let _ = transport.respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_streams, reply) = verified.video([0x75; 16], &[track], &[], None)?;
                        send_reply(send, &reply)
                    });
                } else {
                    let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                        let _ = srv.receive(&token, generation, req_raw)?;
                        Err(WireError::Denied)
                    });
                }
            }
        }

        // 4. Client MUST immediately send RWST to retire the late input route!
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWST") {
                saw_late_stop_srv.store(true, Ordering::SeqCst);
                break;
            }
        }
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    rt.set_capabilities(WorkstationCapabilities {
        microphone: true,
        ..Default::default()
    });
    rt.sync_peripheral_grants(true, true, false);
    rt.sync_clipboard_grant(TEXT);

    // Wait until all 4 routes (input, playback, mic, clipboard) are bound.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && (rt.routes.input.is_none()
            || rt.routes.playback.is_none()
            || rt.routes.microphone.is_none()
            || rt.routes.clipboard.is_none())
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt.routes.input.is_some());
    assert!(rt.routes.playback.is_some());
    assert!(rt.routes.microphone.is_some());
    assert!(rt.routes.clipboard.is_some());
    let focused_key = rt.controller().focused().unwrap();

    // Trigger soft teardown (focus loss) and run 10 consecutive polls + reconcile ticks!
    let _ = rt.handle_focus_loss(&mut sink);
    assert!(rt.is_soft_suspended());
    let _ = phase_tx.send("check-suspended");
    for _ in 0..10 {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        rt.reconcile_channels();
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        reopens_during_suspend.load(Ordering::SeqCst),
        0,
        "H2: zero channels may reopen across repeated polls after soft teardown before refocus"
    );
    assert!(rt.routes.playback.is_none());
    assert!(rt.routes.microphone.is_none());
    assert!(rt.routes.clipboard.is_none());
    assert!(rt.routes.input.is_none());

    // Refocus triggers video keyframe refresh first, then Service::Input bind; wait for
    // video refresh to settle so Service::Input bind is in flight, then immediately blur!
    let _ = phase_tx.send("refocus-started");
    rt.handle_window_focus(focused_key);
    assert!(!rt.is_soft_suspended());
    let input_wait = Instant::now() + Duration::from_secs(3);
    while Instant::now() < input_wait && rt.pending_service_bind != Some(Service::Input) {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.pending_service_bind, Some(Service::Input));
    let _ = rt.handle_focus_loss(&mut sink);
    assert!(rt.desired.input.is_none());
    let _ = phase_tx.send("send-late-accept");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !saw_late_input_stop.load(Ordering::SeqCst) {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !rt.has_input_route(),
        "H2: late input bind acceptance while desired.input is None must NEVER bind input route"
    );
    assert!(
        saw_late_input_stop.load(Ordering::SeqCst),
        "H2: runtime must immediately retire late input bind via RWST"
    );
    server_thread.join().unwrap();
}

#[test]
fn h5_clipboard_pending_bind_grant_change_renegotiates_and_receive_only_local_copy_wins() {
    use nightjar_desktop_media::workstation::clipboard::WorkClipboardBackend;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    #[derive(Default)]
    struct SeqClipState {
        os_text: Option<String>,
        seq: u64,
        owned: bool,
    }
    struct SeqClip(Arc<Mutex<SeqClipState>>);
    impl WorkClipboardBackend for SeqClip {
        fn get_text(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().os_text.clone())
        }
        fn set_text(&mut self, text: &str) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.os_text = Some(text.to_owned());
            g.owned = true;
            Ok(())
        }
        fn note_external_clipboard_update(&mut self) {
            let mut g = self.0.lock().unwrap();
            g.owned = false;
            g.seq = g.seq.saturating_add(1);
        }
        fn local_change_seq(&self) -> u64 {
            self.0.lock().unwrap().seq
        }
        fn owns_current_os_clipboard(&self) -> bool {
            self.0.lock().unwrap().owned
        }
        fn clear_session_state(&mut self) {
            let mut g = self.0.lock().unwrap();
            g.owned = false;
        }
    }

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let (reply_tx, reply_rx) = std::sync::mpsc::channel::<()>();
    let saw_first_retire = Arc::new(AtomicBool::new(false));
    let saw_retire_srv = Arc::clone(&saw_first_retire);

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x80);

        // 1. Wait for first clipboard bind (R+W); hold reply until client changes grant to R-only!
        loop {
            let raw = transport.receive().expect("first clip bind");
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                let _ = reply_rx.recv();
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_ch, reply) = verified.clipboard([0x81; 16], TEXT)?;
                        send_reply(send, &reply)
                    })
                    .expect("reply old RW clipboard bind");
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }

        // 2. Client MUST retire the stale R+W route via RWST and send a fresh R-only RWBN!
        loop {
            let raw = transport.receive().expect("retire + renegotiate");
            if raw.starts_with(b"RWST") {
                saw_retire_srv.store(true, Ordering::SeqCst);
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_ch, reply) = verified.clipboard([0x82; 16], TEXT_READ_ONLY)?;
                        send_reply(send, &reply)
                    })
                    .expect("reply fresh R-only clipboard bind");
                break;
            }
        }
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);

    // Request R+W clipboard bind; wait until RWBN is in flight (`pending_clipboard_bind` set).
    let rw = TEXT;
    let r_only = TEXT_READ_ONLY;
    rt.sync_clipboard_grant(rw);
    poll_while(&mut rt, &mut sink, |rt| rt.pending_clipboard_bind.is_none());
    assert_eq!(rt.pending_clipboard_bind, Some((rw, false)));

    // Revoke write grant BEFORE host replies to R+W bind, then release server reply!
    rt.sync_clipboard_grant(r_only);
    let _ = reply_tx.send(());

    // Runtime MUST retire the stale R+W route and renegotiate R-only!
    poll_while(&mut rt, &mut sink, |rt| {
        rt.confirmed_clipboard_access() != Some(r_only)
    });
    assert!(
        saw_first_retire.load(Ordering::SeqCst),
        "H5: stale pending clipboard bind whose grants changed in flight must be retired via RWST"
    );
    assert_eq!(rt.confirmed_clipboard_access(), Some(r_only));

    // Part B: Receive-only mode (`access.write == false`) local copy supersedes older remote item!
    let clip_state = Arc::new(Mutex::new(SeqClipState {
        os_text: Some("initial".into()),
        seq: 1,
        owned: false,
    }));
    let mut backend = SeqClip(Arc::clone(&clip_state));
    let rev = rt.media_clipboard().current_revision();
    rt.media_clipboard_mut()
        .accept_remote_item(
            rev,
            nightjar_core::work_clipboard::Item::Text("stale-inbound".into()),
        )
        .unwrap();
    // User copies newer text locally while in receive-only mode!
    clip_state.lock().unwrap().os_text = Some("newer-local-user-copy".into());
    backend.note_external_clipboard_update();
    rt.note_external_local_clipboard_change(&backend);
    rt.sync_clipboard_with_os(&mut backend, false);
    assert_eq!(
        clip_state.lock().unwrap().os_text.as_deref(),
        Some("newer-local-user-copy"),
        "H5: stale inbound clipboard update must NEVER overwrite newer local copy in receive-only mode"
    );

    server_thread.join().unwrap();
}

/// The device's clipboard. It is refused `busy` more times, as while another app has it open.
#[derive(Default)]
struct BusyClipboard {
    text: String,
    changes: u64,
    busy: std::cell::Cell<u32>,
}

impl BusyClipboard {
    fn copied_elsewhere(&mut self, text: String, busy: u32) {
        self.text = text;
        self.changes += 1;
        self.busy.set(busy);
    }

    fn open(&self) -> Result<(), String> {
        let Some(left) = self.busy.get().checked_sub(1) else {
            return Ok(());
        };
        self.busy.set(left);
        Err("busy".into())
    }
}

impl WorkClipboardBackend for BusyClipboard {
    fn get_text(&self) -> Result<Option<String>, String> {
        self.open()?;
        Ok(Some(self.text.clone()))
    }
    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.open()?;
        self.text = text.to_owned();
        Ok(())
    }
    fn local_change_seq(&self) -> u64 {
        self.changes
    }
}

#[test]
fn a_copy_from_another_app_reaches_work_when_its_window_has_the_focus_again() {
    use std::time::Duration;

    let (server_id, client_id) = test_peer_identities();
    let server = bind_loopback(&server_id, &client_id);
    let ticket = test_ticket_on(server.port());
    let record = test_record(server_id.certificate_pem());
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let (arrived_tx, arrived) = std::sync::mpsc::channel::<String>();

    let server_thread = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport(&token, generation, Duration::from_secs(5))
            .expect("accept");
        let track = sample_video_track(10, 1280, 720);
        let _ = server_accept_video_bind(&mut transport, &token, generation, [1; 16], &[track]);
        let mut clipboard = None;
        let mut id = 1u8;
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") {
                id += 1;
                transport
                    .respond(|srv, raw, send| -> Result<(), WireError> {
                        let kind = raw.get(5).copied();
                        let verified = srv.receive(&token, generation, raw)?;
                        match kind {
                            Some(5 | 6) => {
                                let track = sample_video_track(10, 1280, 720);
                                let (_, reply) = verified.video([id; 16], &[track], &[], None)?;
                                send_reply(send, &reply)
                            }
                            Some(3 | 9) => {
                                let access = ClipboardAccess {
                                    read: true,
                                    write: true,
                                    ..Default::default()
                                };
                                let (channel, reply) = verified.clipboard([id; 16], access)?;
                                clipboard = Some(channel);
                                send_reply(send, &reply)
                            }
                            _ => {
                                let (_, reply) = verified.input([id; 16])?;
                                send_reply(send, &reply)
                            }
                        }
                    })
                    .expect("answer a request");
            } else if raw.starts_with(b"RWCB") {
                let channel = clipboard.as_mut().expect("bound clipboard");
                let copy = channel.open(&raw).expect("open copy");
                let Item::Text(text) = &copy else {
                    panic!("expected text");
                };
                arrived_tx.send(text.clone()).unwrap();
            }
        }
    });

    let mut rt = WorkSessionRuntime::connect_from_ticket(
        1,
        ticket,
        &record,
        &client_id,
        FakeWindowBackend::default(),
    )
    .unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    rt.switch_presentation(PresentationMode::AppWindows);
    rt.sync_clipboard_grant(ClipboardAccess {
        read: true,
        write: true,
        ..Default::default()
    });
    let mut os = BusyClipboard::default();
    os.copied_elsewhere("from before the session".into(), 0);
    poll_while(&mut rt, &mut sink, |rt| rt.routes.clipboard.is_none());
    for _ in 0..3 {
        rt.sync_clipboard_with_os(&mut os, false);
    }

    let app = sample_surface(10, SurfaceKind::Application, None);
    for round in 0..20 {
        let _ = rt.handle_focus_loss(&mut sink);
        let copy = format!("copy {round}");
        os.copied_elsewhere(copy.clone(), round % 3);
        for _ in 0..3 {
            let _ = rt.poll_channels_or_teardown(&mut sink);
            rt.sync_clipboard_with_os(&mut os, false);
        }
        assert!(arrived.try_recv().is_err(), "nothing leaves without focus");
        rt.handle_window_focus(app.key);
        let mut got = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while got.is_none() && Instant::now() < deadline {
            let _ = rt.poll_channels_or_teardown(&mut sink);
            rt.sync_clipboard_with_os(&mut os, false);
            got = arrived.try_recv().ok();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(got.as_deref(), Some(copy.as_str()), "round {round}");
    }
    // Everything arrived once.
    for _ in 0..5 {
        rt.sync_clipboard_with_os(&mut os, false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(arrived.try_recv().is_err());

    // A copy from Work waits for a busy clipboard too.
    let revision = rt.media_clipboard().current_revision();
    rt.media_clipboard_mut()
        .accept_remote_item(revision, Item::Text("from Work".into()))
        .unwrap();
    os.busy.set(2);
    let deadline = Instant::now() + Duration::from_secs(5);
    while os.text != "from Work" && Instant::now() < deadline {
        rt.sync_clipboard_with_os(&mut os, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(os.text, "from Work");

    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
}

#[test]
fn h6_mute_poll_unmute_resumes_microphone_capture_cleanly() {
    use nightjar_desktop_media::workstation::audio::{NoopWorkMicSource, WORK_MIC_BLOCK_SAMPLES};

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x90);

        let mut mic_ch = None;
        while mic_ch.is_none() {
            let raw = transport.receive().expect("mic bind");
            let kind = raw.get(5).copied();
            transport
                .respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, req_raw)?;
                    if matches!(kind, Some(1 | 2)) {
                        let (ch, reply) = verified.audio([0x91; 16])?;
                        mic_ch = Some(ch);
                        send_reply(send, &reply)?;
                    } else {
                        return Err(WireError::Denied);
                    }
                    Ok(())
                })
                .unwrap_or(());
        }
        let mut mic_ch = mic_ch.unwrap();

        // Receive block #1 (pre-mute) and block #2 (post-unmute after multiple muted polls).
        let raw1 = transport.receive().expect("pre-mute mic block");
        let blk1 = mic_ch.open(&raw1).expect("open block 1");
        assert_eq!(blk1.samples()[0], 111);

        let raw2 = transport.receive().expect("post-unmute mic block");
        let blk2 = mic_ch.open(&raw2).expect("open block 2");
        assert_eq!(blk2.samples()[0], 222);

        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    rt.set_capabilities(WorkstationCapabilities {
        microphone: true,
        ..Default::default()
    });
    rt.sync_peripheral_grants(false, true, false);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_microphone_route());
    assert!(rt.has_microphone_route());

    let mut mic = NoopWorkMicSource::default();
    // 1. Live capture sends block #1.
    mic.push_scripted_samples(&[111i16; WORK_MIC_BLOCK_SAMPLES]);
    assert_eq!(rt.pump_microphone_from_source(&mut mic), 1);

    // 2. Mute, then poll 5 times while muted (must wipe & send 0 blocks without losing mic_enabled!).
    assert!(rt.set_microphone_muted(&mut mic, true, true).unwrap());
    for _ in 0..5 {
        mic.push_scripted_samples(&[999i16; WORK_MIC_BLOCK_SAMPLES]);
        assert_eq!(rt.pump_microphone_from_source(&mut mic), 0);
    }

    // 3. Unmute and pump -> MUST immediately resume live microphone capture and send block #2!
    assert!(!rt.set_microphone_muted(&mut mic, false, true).unwrap());
    assert!(rt.media_audio().mic_enabled());
    mic.push_scripted_samples(&[222i16; WORK_MIC_BLOCK_SAMPLES]);
    assert_eq!(
        rt.pump_microphone_from_source(&mut mic),
        1,
        "H6: mute -> poll -> unmute must resume live microphone capture"
    );

    server_thread.join().unwrap();
}

/// Refuses the next pictures like a decoder that lost its reference.
struct RefusingSink {
    inner: NoopVideoSink,
    refuse: u32,
}

impl WorkVideoSink for RefusingSink {
    fn present_frame(&mut self, surface: SurfaceKey, track: Track, frame: &Frame) -> bool {
        if self.refuse > 0 {
            self.refuse -= 1;
            return false;
        }
        self.inner.present_frame(surface, track, frame)
    }
    fn clear_surface(&mut self, surface: SurfaceKey) {
        self.inner.clear_surface(surface);
    }
    fn clear_all(&mut self) {
        self.inner.clear_all();
    }
}

impl WindowedWorkVideoSink for RefusingSink {
    fn present_frame_to_windows<B: NativeWindowBackend>(
        &mut self,
        surface: SurfaceKey,
        track: Track,
        frame: &Frame,
        _: &mut MultiWindowManager<B>,
    ) -> bool {
        self.present_frame(surface, track, frame)
    }
}

#[test]
fn a_refused_picture_requests_a_keyframe_at_most_once_a_second_and_only_for_a_visible_window() {
    const HEVC_IDR: &[u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
    let (server_id, client_id) = test_peer_identities();
    let server = bind_loopback(&server_id, &client_id);
    let ticket = test_ticket_on(server.port());
    let record = test_record(server_id.certificate_pem());
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let (send_refused, refused) = std::sync::mpsc::channel::<()>();

    let host = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport(&token, generation, Duration::from_secs(5))
            .expect("accept");
        let mut track = sample_video_track(10, 1280, 720);
        let keys =
            server_accept_video_bind(&mut transport, &token, generation, [0xB1; 16], &[track]);
        let raw = transport.receive().expect("input bind");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&4));
        transport
            .respond(|srv, req_raw, send| -> Result<(), WireError> {
                let (_, reply) = srv
                    .receive(&token, generation, req_raw)?
                    .input([0xB2; 16])?;
                send_reply(send, &reply)
            })
            .expect("accept input bind");
        refused.recv().unwrap();
        for rec in test_aes_gcm::build_rwvd_idr_records(generation, 10, 1, &keys[0], 2, HEVC_IDR) {
            transport.send(&rec).unwrap();
        }

        let mut requests = Vec::new();
        while let Ok(raw) = transport.receive() {
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            if !matches!(raw.get(5), Some(5 | 6)) {
                let _ = transport.respond(|srv, req_raw, _| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
                continue;
            }
            requests.push(Instant::now());
            track.incarnation += 1;
            let key = transport
                .respond(|srv, req_raw, send| -> Result<[u8; 16], WireError> {
                    let (streams, reply) = srv.receive(&token, generation, req_raw)?.video(
                        [0xC0 + requests.len() as u8; 16],
                        &[track],
                        &[],
                        None,
                    )?;
                    let key = *streams[0].key;
                    send_reply(send, &reply)?;
                    Ok(key)
                })
                .expect("accept keyframe request");
            for rec in test_aes_gcm::build_rwvd_idr_records(
                generation,
                10,
                track.incarnation,
                &key,
                1,
                HEVC_IDR,
            ) {
                let _ = transport.send(&rec);
            }
        }
        requests
    });

    let mut rt = WorkSessionRuntime::connect_from_ticket(
        1,
        ticket,
        &record,
        &client_id,
        FakeWindowBackend::default(),
    )
    .unwrap();
    let mut sink = RefusingSink {
        inner: NoopVideoSink::default(),
        refuse: 0,
    };
    drain_video_bind(&mut rt, &mut sink);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert!(rt.has_input_route());

    // A minimized window can't show the picture anyway. Keep input running.
    let surface = rt.windows().surface_keys()[0];
    rt.windows.set_local_minimized(surface, true);
    sink.refuse = 1;
    send_refused.send(()).unwrap();
    poll_while(&mut rt, &mut sink, |rt| rt.lost_pictures.is_empty());
    for _ in 0..20 {
        let _ = rt.poll_channels_or_teardown(&mut sink);
    }
    assert!(rt.media_video().needs_idr(surface));
    assert!(rt.has_input_route() && rt.video_revision == 1 && !rt.pending_video_negotiation());

    // Once it is back, the first request goes out. Its keyframe is refused too.
    rt.windows.set_local_minimized(surface, false);
    sink.refuse = 1;
    assert_eq!(sink.inner.presented_count, 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while sink.inner.presented_count < 2 && Instant::now() < deadline {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(sink.inner.presented_count, 2, "the window recovered");
    let settled = Instant::now() + Duration::from_millis(300);
    while Instant::now() < settled {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt.lost_pictures.is_empty());
    drop(rt);

    let requests = host.join().unwrap();
    assert_eq!(requests.len(), 2, "one request for each refused picture");
    assert!(requests[1] - requests[0] >= Duration::from_millis(900));
}

/// nightjar #443: Nightjar gave up for good after an answer it couldn't use.
#[test]
fn an_answer_of_no_use_is_asked_for_again_with_a_new_number() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    // Like a real PC, this one refuses a number it has already agreed to.
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let mut agreed = 0;
        while let Ok(raw) = transport.receive() {
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            let number = u64::from_le_bytes(raw[56..64].try_into().unwrap());
            let video = matches!(raw.get(5), Some(5 | 6));
            assert!(!video || number > agreed, "{number} after {agreed}");
            let _ = transport.respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, req_raw)?;
                if !video {
                    return Err(WireError::Denied);
                }
                agreed = number;
                let track = sample_video_track(10, 1280, 720);
                let (_, reply) = verified.video([0xD2; 16], &[track], &[], None)?;
                send_reply(send, &reply)
            });
        }
        agreed
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    for number in 1..=3 {
        assert_eq!(rt.last_video_request, number);
        // Another layout comes first, so the PC's answer belongs to nothing any more.
        let surface = sample_surface(20, SurfaceKind::Application, None);
        let layout = SurfaceSnapshot {
            stamp: rt.stamp(),
            revision: number,
            surfaces: vec![surface],
            focused: Some(surface.key),
        };
        rt.reconcile_snapshot(layout, &mut sink).unwrap();
        poll_while(&mut rt, &mut sink, |rt| {
            rt.last_video_request == number && rt.no_picture().is_none()
        });
    }
    assert_eq!(rt.no_picture(), Some(NoPicture::UselessAnswer));
    assert!(!rt.has_host_video_tracks());

    poll_while(&mut rt, &mut sink, |rt| !rt.has_host_video_tracks());
    assert!(rt.has_host_video_tracks(), "the next answer is of use");
    assert_eq!(rt.no_picture(), None);
    drop(rt);
    assert_eq!(host.join().unwrap(), 4);
}

#[test]
fn a_picture_that_never_comes_or_never_shows_is_named() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let (send_picture, picture_wanted) = std::sync::mpsc::channel::<()>();
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let mut tracks = [sample_video_track(10, 1280, 720)];
        let keys =
            server_accept_video_bind_only(&mut transport, &token, generation, [0xD3; 16], &tracks);
        picture_wanted.recv().unwrap();
        let hevc: &[u8] = include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
        for rec in test_aes_gcm::build_rwvd_idr_records(generation, 10, 1, &keys[0], 1, hevc) {
            transport.send(&rec).unwrap();
        }
        // The lost picture is asked for again.
        tracks[0].incarnation = 2;
        server_accept_video_bind(&mut transport, &token, generation, [0xD4; 16], &tracks);
        while transport.receive().is_ok() {}
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = RefusingSink {
        inner: NoopVideoSink::default(),
        refuse: 1,
    };
    poll_while(&mut rt, &mut sink, |rt| !rt.has_host_video_tracks());
    let wait = |rt: &mut WorkSessionRuntime<_>, seconds| {
        let now = Instant::now();
        for second in 0..=seconds {
            rt.note_overdue_picture(now + Duration::from_secs(second));
        }
        rt.no_picture()
    };
    assert_eq!(wait(&mut rt, 5), None, "it is still early");
    assert_eq!(wait(&mut rt, 20), Some(NoPicture::NoneCame));

    send_picture.send(()).unwrap();
    poll_while(&mut rt, &mut sink, |rt| rt.lost_pictures.is_empty());
    assert_eq!(wait(&mut rt, 20), Some(NoPicture::NotShown));

    poll_while(&mut rt, &mut sink, |rt| rt.no_picture().is_some());
    assert_eq!((rt.no_picture(), sink.inner.presented_count), (None, 1));
    drop(rt);
    host.join().unwrap();
}

/// The PC stops the old windows without a word when it refuses at the subscription itself.
#[test]
fn an_old_picture_counts_as_going_on_only_for_a_few_seconds() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let track = sample_video_track(10, 1280, 720);
        server_accept_video_bind(&mut transport, &token, generation, [0xD7; 16], &[track]);
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    poll_while(&mut rt, &mut sink, |rt| !rt.has_presented_frame());
    assert!(rt.has_presented_frame());
    assert!(!rt.old_layout_goes_on(Instant::now()), "nothing failed");

    rt.request_video_renegotiation();
    poll_while(&mut rt, &mut sink, |rt| rt.no_picture().is_none());
    assert_eq!(rt.no_picture(), Some(NoPicture::Refused));
    let now = Instant::now();
    assert!(rt.old_layout_goes_on(now));
    assert!(!rt.old_layout_goes_on(now + Duration::from_secs(5)));
    drop(rt);
    host.join().unwrap();
}

/// A program that had just opened stayed away: the PC refused once, and nobody asked again.
#[test]
fn a_refused_layout_is_asked_for_again_while_only_a_hidden_window_lost_a_picture() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        accept_desktop(&mut transport, &token, generation, 0xD8);
        let mut layout = [10, 20].map(|window| sample_video_track(window, 1280, 720));
        layout[0].incarnation = 2;
        let mut asked = 0;
        while let Ok(raw) = transport.receive() {
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            let video = matches!(raw.get(5), Some(5 | 6));
            asked += u32::from(video);
            let _ = transport.respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, req_raw)?;
                if !video || asked == 1 {
                    return Err(WireError::Denied);
                }
                let (_, reply) = verified.video([0xD9; 16], &layout, &[], None)?;
                send_reply(send, &reply)
            });
        }
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    poll_while(&mut rt, &mut sink, |rt| !rt.has_presented_frame());
    let minimized = rt.windows.surface_keys()[0];
    rt.windows.set_local_minimized(minimized, true);
    rt.note_lost_picture(minimized);
    rt.request_video_renegotiation();
    poll_while(&mut rt, &mut sink, |rt| rt.windows.surface_count() < 2);
    assert_eq!(rt.windows.surface_count(), 2);
    drop(rt);
    host.join().unwrap();
}

/// Nobody told the person: without a window there was nothing to watch.
#[test]
fn a_window_that_cannot_open_here_is_named_until_one_does() {
    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let host = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        for (id, incarnation) in [([0xD5; 16], 1), ([0xD6; 16], 2)] {
            let mut track = sample_video_track(10, 1280, 720);
            track.incarnation = incarnation;
            server_accept_video_bind(&mut transport, &token, generation, id, &[track]);
        }
        while transport.receive().is_ok() {}
    });

    let mut backend = FakeWindowBackend::default();
    backend.refuse = Some("out of windows".to_owned());
    let mut rt =
        WorkSessionRuntime::connect_from_ticket(1, ticket, &record, &client_id, backend).unwrap();
    let mut sink = NoopVideoSink::default();
    poll_while(&mut rt, &mut sink, |rt| !rt.has_host_video_tracks());
    assert!(rt.windows.surface_keys().is_empty());
    assert_eq!(rt.window_did_not_open.as_deref(), Some("out of windows"));
    let wait = |rt: &mut WorkSessionRuntime<_>| {
        let now = Instant::now();
        for second in 0..20 {
            rt.note_overdue_picture(now + Duration::from_secs(second));
        }
        rt.no_picture()
    };
    assert!(wait(&mut rt).is_some(), "a missing window shows nothing");

    rt.windows.backend_mut().refuse = None;
    rt.request_video_renegotiation();
    poll_while(&mut rt, &mut sink, |rt| {
        rt.windows.surface_keys().is_empty()
    });
    assert_eq!(rt.window_did_not_open, None);
    drop(rt);
    host.join().unwrap();
}

#[test]
fn work_without_a_window_says_so_and_shows_the_next_one() {
    const HEVC_IDR: &[u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
    let (server_id, client_id) = test_peer_identities();
    let server = bind_loopback(&server_id, &client_id);
    let ticket = test_ticket_on(server.port());
    let record = test_record(server_id.certificate_pem());
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    // The only window closes. The next one opens after two refused requests.
    let host = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport(&token, generation, Duration::from_secs(5))
            .expect("accept");
        let mut asked = Vec::new();
        while let Ok(raw) = transport.receive() {
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            let video = matches!(raw.get(5), Some(5 | 6));
            if video {
                asked.push(Instant::now());
            }
            if !video || !matches!(asked.len(), 1 | 4) {
                let _ = transport.respond(|srv, req_raw, _| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
                continue;
            }
            let mut track = sample_video_track(10, 1280, 720);
            track.incarnation = asked.len() as u64;
            let key = transport
                .respond(|srv, req_raw, send| -> Result<[u8; 16], WireError> {
                    let (streams, reply) = srv.receive(&token, generation, req_raw)?.video(
                        [0xD1; 16],
                        &[track],
                        &[],
                        None,
                    )?;
                    let key = *streams[0].key;
                    send_reply(send, &reply)?;
                    Ok(key)
                })
                .expect("accept video request");
            for rec in test_aes_gcm::build_rwvd_idr_records(
                generation,
                track.window,
                track.incarnation,
                &key,
                1,
                HEVC_IDR,
            ) {
                transport.send(&rec).unwrap();
            }
            if asked.len() == 1 {
                let mut record = b"RWVD\x01\0\0\0".to_vec();
                for id in [generation, track.window, track.incarnation] {
                    record.extend_from_slice(&id.to_le_bytes());
                }
                record.extend_from_slice(&nightjar_core::work_video::end_of_track(&key, &track));
                transport.send(&record).unwrap();
            }
        }
        asked
    });

    let mut rt = WorkSessionRuntime::connect(
        1,
        ticket,
        &record,
        &client_id,
        FakeWindowBackend::default(),
        true,
    )
    .unwrap();
    let mut sink = NoopVideoSink::default();
    let mut notices = Vec::new();
    let mut states = vec![false];
    let deadline = Instant::now() + Duration::from_secs(10);
    while sink.presented_count < 2 && Instant::now() < deadline {
        rt.poll_channels_or_teardown(&mut sink)
            .unwrap_or_else(|_| panic!("the connection stays"));
        notices.extend(rt.take_window_notice());
        if states.last() != Some(&rt.no_window_open()) {
            states.push(rt.no_window_open());
            assert_eq!(
                rt.windows.surface_count(),
                1,
                "the window stays for the message"
            );
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(sink.presented_count, 2, "the next window shows by itself");
    assert_eq!(states, [false, true, false]);
    assert!(notices.is_empty(), "{notices:?}");
    assert!(rt.is_active() && rt.video_negotiation_error().is_none());
    drop(rt);

    let asked = host.join().unwrap();
    assert_eq!(asked.len(), 4);
    for (earlier, later) in [(1, 2), (2, 3)] {
        let wait = asked[later] - asked[earlier];
        assert!(wait >= Duration::from_millis(900), "{wait:?}");
    }
}

#[test]
fn a_window_the_host_stopped_is_asked_for_again_and_reported_if_it_keeps_failing() {
    const HEVC_IDR: &[u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");
    let (server_id, client_id) = test_peer_identities();
    let server = bind_loopback(&server_id, &client_id);
    let ticket = test_ticket_on(server.port());
    let record = test_record(server_id.certificate_pem());
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    // The window fails right after each of the first three layouts.
    let host =
        std::thread::spawn(move || {
            let mut transport = server
                .accept_transport(&token, generation, Duration::from_secs(5))
                .expect("accept");
            let mut layouts = 0u8;
            while let Ok(raw) = transport.receive() {
                if !raw.starts_with(b"RWBN") {
                    continue;
                }
                if !matches!(raw.get(5), Some(5 | 6)) {
                    let _ = transport.respond(|srv, req_raw, _| -> Result<(), WireError> {
                        let _ = srv.receive(&token, generation, req_raw)?;
                        Err(WireError::Denied)
                    });
                    continue;
                }
                assert_eq!(raw[6] & 2, 2, "every request asks to hear about the end");
                layouts += 1;
                let mut track = sample_video_track(10, 1280, 720);
                track.incarnation = u64::from(layouts);
                let key =
                    transport
                        .respond(|srv, req_raw, send| -> Result<[u8; 16], WireError> {
                            let (streams, reply) = srv
                                .receive(&token, generation, req_raw)?
                                .video([0xC0 + layouts; 16], &[track], &[], None)?;
                            let key = *streams[0].key;
                            send_reply(send, &reply)?;
                            Ok(key)
                        })
                        .expect("accept video request");
                if layouts <= 3 {
                    let end = nightjar_core::work_video::end_of_track(&key, &track);
                    let mut record = b"RWVD\x01\0\0\0".to_vec();
                    for id in [generation, track.window, track.incarnation] {
                        record.extend_from_slice(&id.to_le_bytes());
                    }
                    record.extend_from_slice(&end);
                    transport.send(&record).unwrap();
                } else {
                    for rec in test_aes_gcm::build_rwvd_idr_records(
                        generation,
                        track.window,
                        track.incarnation,
                        &key,
                        1,
                        HEVC_IDR,
                    ) {
                        let _ = transport.send(&rec);
                    }
                }
            }
            layouts
        });

    let mut rt = WorkSessionRuntime::connect(
        1,
        ticket,
        &record,
        &client_id,
        FakeWindowBackend::default(),
        true,
    )
    .unwrap();
    let mut sink = NoopVideoSink::default();
    let mut notices = Vec::new();
    // The requests wait 0, 1 and 2 seconds.
    let deadline = Instant::now() + Duration::from_secs(8);
    while sink.presented_count == 0 && Instant::now() < deadline {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        if let Some(notice) = rt.take_window_notice() {
            notices.push((rt.video_revision, notice));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(sink.presented_count, 1, "the window came back");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(
        notices[0].0, 3,
        "only a window that came back and stopped again gets a message"
    );
    drop(rt);
    assert_eq!(host.join().unwrap(), 4);
}

#[test]
fn h2_soft_suspended_blocks_video_negotiation_drops_frames_and_requests_keyframe_on_resume() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    const HEVC_IDR: &[u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let resumed_flag = Arc::new(AtomicBool::new(false));
    let resumed_srv = Arc::clone(&resumed_flag);
    let premature_video_binds = Arc::new(AtomicUsize::new(0));
    let premature_srv = Arc::clone(&premature_video_binds);
    let resume_video_binds = Arc::new(AtomicUsize::new(0));
    let resume_srv = Arc::clone(&resume_video_binds);
    let (send_suspended_frame_tx, send_suspended_frame_rx) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let keys = accept_desktop(&mut transport, &token, generation, 0xA1);

        // Accept the initial Service::Input bind that runs right after frame 1 presents,
        // so the connection is idle before focus loss.
        let raw_in = transport.receive().expect("initial input bind");
        assert!(raw_in.starts_with(b"RWBN") && raw_in.get(5) == Some(&4));
        accept_input(&mut transport, &token, generation, [0xA9; 16])
            .expect("accept initial input bind");

        // Wait until client enters soft suspend, then push a real encrypted RWVD IDR frame
        // while the client is soft-suspended!
        let _ = send_suspended_frame_rx.recv();
        for rec in test_aes_gcm::build_rwvd_idr_records(generation, 10, 1, &keys[0], 2, HEVC_IDR) {
            transport.send(&rec).expect("send suspended RWVD frame");
        }

        // Wait for any subsequent control packets: NO video RWBN may arrive before refocus,
        // and once refocused, the client MUST request a fresh video keyframe negotiation!
        let mut resumed_track = sample_video_track(10, 1280, 720);
        resumed_track.incarnation = 2;
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                if !resumed_srv.load(Ordering::SeqCst) {
                    premature_srv.fetch_add(1, Ordering::SeqCst);
                } else {
                    resume_srv.fetch_add(1, Ordering::SeqCst);
                }
                let next_keys = transport
                    .respond(|srv, req_raw, send| -> Result<Vec<[u8; 16]>, WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (streams, reply) =
                            verified.video([0xA2; 16], &[resumed_track], &[], None)?;
                        let ks: Vec<[u8; 16]> = streams.into_iter().map(|s| *s.key).collect();
                        send_reply(send, &reply)?;
                        Ok(ks)
                    })
                    .expect("accept resume video negotiation");
                for rec in test_aes_gcm::build_rwvd_idr_records(
                    generation,
                    10,
                    2,
                    &next_keys[0],
                    3,
                    HEVC_IDR,
                ) {
                    let _ = transport.send(&rec);
                }
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        let _ = done_rx.recv();
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    let init_input_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < init_input_deadline && !rt.has_input_route() {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt.has_input_route());
    let surface = rt.windows().surface_keys()[0];
    let presented_before_suspend = sink.presented_count;
    assert!(presented_before_suspend >= 1);
    assert!(
        !rt.windows().descriptor(surface).unwrap().frame_cleared,
        "frame must be visible before focus loss"
    );

    // 1. Focus loss -> soft suspend clears windows AND gates video negotiation + incoming frames!
    let _ = rt.handle_focus_loss(&mut sink);
    assert!(rt.is_soft_suspended());
    assert!(rt.windows().descriptor(surface).unwrap().frame_cleared);

    // Even if a display/app update requests video renegotiation while soft-suspended,
    // `reconcile_channels` MUST NOT start video negotiation!
    rt.request_video_renegotiation();
    assert!(
        !rt.pending_video_negotiation(),
        "H2: video negotiation must NOT start while soft_suspended"
    );
    rt.desired.video = false;

    // 2. Host sends a real encrypted RWVD IDR frame while client is soft-suspended ->
    //    client MUST drop/ignore it without repainting cleared windows!
    let _ = send_suspended_frame_tx.send(());
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline && !rt.video_keyframe_needed_on_resume {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        rt.reconcile_channels();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        rt.video_keyframe_needed_on_resume,
        "H2: incoming RWVD frame while soft-suspended must mark keyframe needed on resume"
    );
    assert_eq!(
        sink.presented_count, presented_before_suspend,
        "H2: incoming decoded video frames must NEVER repaint cleared windows while soft_suspended"
    );
    assert!(
        rt.windows().descriptor(surface).unwrap().frame_cleared,
        "H2: window must remain cleared while soft_suspended"
    );
    assert!(rt.media_video().needs_idr(surface));
    assert_eq!(
        premature_video_binds.load(Ordering::SeqCst),
        0,
        "H2: zero video negotiations may be sent on the wire while soft_suspended"
    );

    // 3. Explicit refocus -> MUST clear soft_suspended AND automatically request fresh
    //    keyframe / video renegotiation!
    resumed_flag.store(true, Ordering::SeqCst);
    rt.handle_window_focus(surface);
    assert!(!rt.is_soft_suspended());
    assert!(
        rt.pending_video_negotiation(),
        "H2: refocus after dropped suspended frames must request fresh video keyframe negotiation"
    );

    let resume_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < resume_deadline
        && (rt.pending_video_negotiation() || sink.presented_count <= presented_before_suspend)
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        resume_video_binds.load(Ordering::SeqCst),
        1,
        "H2: refocus must complete exactly one fresh video keyframe negotiation"
    );
    assert!(
        sink.presented_count > presented_before_suspend,
        "H2: fresh IDR frame after refocus must present cleanly"
    );

    let _ = done_tx.send(());
    server_thread.join().unwrap();
}

#[test]
fn h2_immediate_refocus_without_intervening_packets_still_requests_keyframe() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const HEVC_IDR: &[u8] =
        include_bytes!("../../../../desktop-media/tests/fixtures/hevc-420-8.bin");

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let resume_video_binds = Arc::new(AtomicUsize::new(0));
    let resume_srv = Arc::clone(&resume_video_binds);
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _keys = accept_desktop(&mut transport, &token, generation, 0xB1);
        // Accept initial Service::Input bind so connection is idle before focus loss.
        let raw_in = transport.receive().expect("initial input bind");
        assert!(raw_in.starts_with(b"RWBN") && raw_in.get(5) == Some(&4));
        accept_input(&mut transport, &token, generation, [0xB9; 16])
            .expect("accept initial input bind");
        // Send zero packets during focus loss; expect immediate keyframe renegotiation on refocus!
        let mut resumed_track = sample_video_track(10, 1280, 720);
        resumed_track.incarnation = 2;
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                resume_srv.fetch_add(1, Ordering::SeqCst);
                let next_keys = transport
                    .respond(|srv, req_raw, send| -> Result<Vec<[u8; 16]>, WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (streams, reply) =
                            verified.video([0xB2; 16], &[resumed_track], &[], None)?;
                        let ks: Vec<[u8; 16]> = streams.into_iter().map(|s| *s.key).collect();
                        send_reply(send, &reply)?;
                        Ok(ks)
                    })
                    .expect("accept immediate refocus video negotiation");
                for rec in test_aes_gcm::build_rwvd_idr_records(
                    generation,
                    10,
                    2,
                    &next_keys[0],
                    2,
                    HEVC_IDR,
                ) {
                    let _ = transport.send(&rec);
                }
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        let _ = done_rx.recv();
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).expect("connect");
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    let init_input_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < init_input_deadline && !rt.has_input_route() {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rt.has_input_route());
    assert!(rt.has_host_video_tracks());
    let surface = rt.windows().surface_keys()[0];
    let presented_before = sink.presented_count;

    // Immediate focus loss -> immediate refocus with ZERO intervening packets!
    let _ = rt.handle_focus_loss(&mut sink);
    assert!(rt.is_soft_suspended());
    rt.handle_window_focus(surface);
    assert!(
        rt.pending_video_negotiation(),
        "H2: immediate refocus without intervening packets must still request fresh keyframe negotiation"
    );
    let resume_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < resume_deadline
        && (rt.pending_video_negotiation() || sink.presented_count <= presented_before)
    {
        let _ = rt.poll_channels_or_teardown(&mut sink);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        resume_video_binds.load(Ordering::SeqCst),
        1,
        "H2: immediate refocus must complete fresh video keyframe negotiation"
    );
    assert!(sink.presented_count > presented_before);
    let _ = done_tx.send(());
    server_thread.join().unwrap();
}

#[test]
fn h5_obsolete_clipboard_bind_refusal_after_narrowing_renegotiates_read_only() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;

    let (refuse_tx, refuse_rx) = std::sync::mpsc::channel::<()>();
    let clip_binds = Arc::new(AtomicUsize::new(0));
    let clip_binds_srv = Arc::clone(&clip_binds);

    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0xB0);

        // 1. Hold first clipboard bind (R+W) until client narrows grant to R-only, then REFUSE it!
        loop {
            let raw = transport.receive().expect("first clip bind");
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                clip_binds_srv.fetch_add(1, Ordering::SeqCst);
                let _ = refuse_rx.recv();
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }

        // 2. Client MUST NOT clear desired read-only grant; it MUST automatically renegotiate R-only!
        loop {
            let raw = transport.receive().expect("renegotiated R-only clip bind");
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                clip_binds_srv.fetch_add(1, Ordering::SeqCst);
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_ch, reply) = verified.clipboard([0xB1; 16], TEXT_READ_ONLY)?;
                        send_reply(send, &reply)
                    })
                    .expect("accept renegotiated R-only clipboard bind");
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive(&token, generation, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);

    let rw = TEXT;
    let r_only = TEXT_READ_ONLY;

    // 1. Start R+W clipboard bind and wait until it is in flight.
    rt.sync_clipboard_grant(rw);
    poll_while(&mut rt, &mut sink, |rt| rt.pending_clipboard_bind.is_none());
    assert_eq!(rt.pending_clipboard_bind, Some((rw, false)));

    // 2. Narrow live grant to read-only BEFORE host refuses the obsolete R+W request!
    rt.sync_clipboard_grant(r_only);
    assert_eq!(rt.desired.clipboard, Some((r_only, false)));
    let _ = refuse_tx.send(());

    // 3. Runtime MUST ignore the obsolete refusal's wipe and automatically bind read-only!
    poll_while(&mut rt, &mut sink, |rt| {
        rt.confirmed_clipboard_access() != Some(r_only)
    });
    assert_eq!(
        clip_binds.load(Ordering::SeqCst),
        2,
        "H5: obsolete R+W refusal must trigger automatic R-only renegotiation"
    );
    assert_eq!(rt.desired.clipboard, Some((r_only, false)));
    assert_eq!(rt.confirmed_clipboard_access(), Some(r_only));
    assert!(rt.routes.clipboard.is_some());

    server_thread.join().unwrap();
}

#[test]
fn loopback_failed_clipboard_upload_announcement_preserves_next_bind_sequence() {
    use crate::workstation::files::open_and_hash_local_file;
    use std::io::Write;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"clipboard-announce-failure-payload".to_vec();
    let digest = fingerprint(&payload);
    let good_entry = FileEntry {
        share: 1,
        source: 88,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "good.txt".into(),
    };
    let good_entry_srv = FileEntry {
        share: 1,
        source: 88,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "good.txt".into(),
    };
    let expected_file = work_files::File {
        direction: FileDirection::Upload,
        share: 1,
        source: 88,
        version: 1,
        destination: 1,
        size: payload.len() as u64,
        sha256: digest,
    };
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x74);
        let mut clip_ch = None;
        while clip_ch.is_none() {
            let raw_bind = transport.receive().expect("clip bind");
            let kind = raw_bind.get(5).copied();
            transport
                .respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, raw)?;
                    match kind {
                        Some(3 | 9) => {
                            let (ch, reply) = verified.clipboard([0x75; 16], TEXT_AND_FILES)?;
                            clip_ch = Some(ch);
                            send_reply(send, &reply)?;
                        }
                        _ => {
                            let (_in_ch, reply) = verified.input([0x76; 16])?;
                            send_reply(send, &reply)?;
                        }
                    }
                    Ok(())
                })
                .expect("reply clipboard bind");
        }
        let mut clip_ch = clip_ch.unwrap();
        // The failed empty-name announcement must not send any offer or skip RWBN sequence.
        let offer_raw = transport
            .receive()
            .expect("valid offer after failed announcement");
        let item = clip_ch.open(&offer_raw).expect("open valid file offer");
        assert_eq!(item, Item::Files(vec![good_entry_srv]));
        let raw = transport.receive().expect("kind 7 upload request");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&7));
        transport
            .respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, req_raw)?;
                let (_req, _ch, reply) = verified.file([0x77; 16], expected_file, false)?;
                send_reply(send, &reply)
            })
            .expect("verify kind 7 upload on same transport");
        let _ = transport.receive();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    rt.sync_file_grants(true, true);
    let access = TEXT_AND_FILES;
    rt.sync_clipboard_grant(access);
    poll_while(&mut rt, &mut sink, |rt| !rt.clipboard_file_upload_ready());
    assert!(rt.clipboard_file_upload_ready());

    let path = std::env::temp_dir().join(format!(
        "nightjar-work-clip-announce-fail-{}.bin",
        std::process::id()
    ));
    {
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&payload).unwrap();
    }
    let cancel = AtomicBool::new(false);
    let (bad_handle, _, _) = open_and_hash_local_file(&path, &cancel).unwrap();
    let revision_before = rt.media_clipboard().current_revision();
    let bad_entry = FileEntry {
        name: String::new(),
        ..good_entry
    };
    let announce_err = rt
        .start_clipboard_upload(&bad_entry, bad_handle)
        .expect_err("invalid clipboard upload announcement must fail");
    assert!(announce_err.contains("wire validation"), "{announce_err}");
    assert!(rt.pending_file.is_none());
    assert!(rt.file_transfers.is_empty());
    assert_eq!(rt.active_transfer_id, None);
    assert_eq!(
        rt.media_clipboard().current_revision(),
        revision_before,
        "failed announcement must not queue extra clipboard plaintext"
    );
    assert!(rt.has_live_channels());
    assert!(!rt.needs_transport_reset());
    assert!(!rt.has_transport_failed());

    let (good_handle, _, _) = open_and_hash_local_file(&path, &cancel).unwrap();
    let upload_id = rt
        .start_clipboard_upload(
            &FileEntry {
                share: 1,
                source: 88,
                version: 1,
                size: payload.len() as u64,
                sha256: digest,
                name: "good.txt".into(),
            },
            good_handle,
        )
        .expect("next clip bind after failed announcement must work");
    poll_while(&mut rt, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt.pending_file.is_none());
    assert!(rt.file_transfers[&upload_id].transfer.is_some());
    assert_eq!(rt.active_transfer_id, Some(upload_id));
    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

fn run_direct_upload_pause_before_reply(early_resume: bool) {
    use crate::workstation::files::open_and_hash_local_file;
    use std::io::Write;
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"direct-upload-pause-payload".to_vec();
    let digest = fingerprint(&payload);
    let prep = PreparedUpload {
        share_id: 7,
        source_id: 801,
        destination_id: 901,
        version: 2,
        policy_revision: 12,
    };
    let expected_file = work_files::File {
        direction: FileDirection::Upload,
        share: prep.share_id,
        source: prep.source_id,
        version: prep.version,
        destination: prep.destination_id,
        size: payload.len() as u64,
        sha256: digest,
    };
    let (bind_tx, bind_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x78);
        let mut saw_upload_bind = false;
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&11) {
                assert!(
                    !saw_upload_bind,
                    "early resume must not start another upload bind"
                );
                saw_upload_bind = true;
                let _ = bind_tx.send(());
                release_rx
                    .recv_timeout(Duration::from_secs(3))
                    .expect("release upload reply");
                transport
                    .respond(|srv, req_raw, send| -> Result<(), WireError> {
                        let verified = srv.receive(&token, generation, req_raw)?;
                        let (_req, _ch, reply) =
                            verified.direct_file([0x79; 16], expected_file, 12)?;
                        send_reply(send, &reply)
                    })
                    .expect("accept direct upload");
            } else if raw.starts_with(b"RWFT") {
                assert!(raw.starts_with(b"RWFT"));
                let _ = chunk_tx.send(());
                break;
            } else if raw.starts_with(b"RWBN") {
                accept_input(&mut transport, &token, generation, [0x7A; 16])
                    .expect("reply input bind");
            }
        }
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    poll_while(&mut rt, &mut sink, |rt| !rt.has_input_route());
    assert!(rt.has_input_route());
    rt.sync_file_grants(true, true);
    settle_loopback_channels(&mut rt, &mut sink);

    let path = std::env::temp_dir().join(format!(
        "nightjar-work-direct-upload-pause-{}-{}.bin",
        std::process::id(),
        early_resume
    ));
    {
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&payload).unwrap();
    }
    let cancel = AtomicBool::new(false);
    let (handle, hash, size) = open_and_hash_local_file(&path, &cancel).unwrap();
    let upload_id = rt
        .start_direct_upload(&prep, "pause.txt".into(), handle, size, hash)
        .unwrap();
    bind_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(rt.pending_file.is_some());
    assert!(rt.pause_file_transfer(upload_id));
    assert_eq!(
        rt.file_transfers[&upload_id].status,
        TransferStatus::PausedResumable
    );
    assert!(rt.file_transfers[&upload_id].user_paused);
    if early_resume {
        rt.resume_file_transfer(upload_id, true).unwrap();
        assert!(
            rt.pending_file.is_some(),
            "early resume must not consume the pending bind"
        );
        assert_eq!(
            rt.file_transfers[&upload_id].status,
            TransferStatus::InProgress
        );
        assert!(!rt.file_transfers[&upload_id].user_paused);
    }
    release_tx.send(()).unwrap();
    poll_while(&mut rt, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt.pending_file.is_none());
    assert!(rt.file_transfers[&upload_id].transfer.is_some());
    assert_eq!(rt.active_transfer_id, Some(upload_id));
    if early_resume {
        assert_eq!(
            rt.file_transfers[&upload_id].status,
            TransferStatus::InProgress
        );
        assert!(!rt.file_transfers[&upload_id].user_paused);
        rt.pump_file_transfers();
        chunk_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("early-resumed upload must send its chunk after acceptance");
    } else {
        assert_eq!(
            rt.file_transfers[&upload_id].status,
            TransferStatus::PausedResumable
        );
        assert!(rt.file_transfers[&upload_id].user_paused);
        rt.pump_file_transfers();
        assert!(
            chunk_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "paused accepted upload must not send chunks before explicit resume"
        );
        rt.resume_file_transfer(upload_id, true).unwrap();
        assert_eq!(
            rt.file_transfers[&upload_id].status,
            TransferStatus::InProgress
        );
        assert!(!rt.file_transfers[&upload_id].user_paused);
        chunk_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("explicit resume must send the upload chunk");
    }
    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn loopback_pause_before_direct_upload_reply_holds_chunks_until_resume() {
    run_direct_upload_pause_before_reply(false);
}

#[test]
fn loopback_early_resume_before_direct_upload_reply_activates_on_acceptance() {
    run_direct_upload_pause_before_reply(true);
}

#[test]
fn loopback_pause_before_clipboard_upload_reply_holds_chunks_until_resume() {
    use crate::workstation::files::open_and_hash_local_file;
    use std::io::Write;
    use std::time::Duration;

    let (server, ticket, record, client_id) = loopback_pc();
    let token = ticket.attachment_token.clone();
    let generation = ticket.generation;
    let payload = b"clipboard-upload-pause-payload".to_vec();
    let digest = fingerprint(&payload);
    let entry = FileEntry {
        share: 1,
        source: 91,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "clip-pause.txt".into(),
    };
    let entry_srv = FileEntry {
        share: 1,
        source: 91,
        version: 1,
        size: payload.len() as u64,
        sha256: digest,
        name: "clip-pause.txt".into(),
    };
    let expected_file = work_files::File {
        direction: FileDirection::Upload,
        share: 1,
        source: 91,
        version: 1,
        destination: 1,
        size: payload.len() as u64,
        sha256: digest,
    };
    let (bind_tx, bind_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = accept(server, &token, generation);
        let _ = accept_desktop(&mut transport, &token, generation, 0x7B);
        let mut clip_ch = None;
        while clip_ch.is_none() {
            let raw_bind = transport.receive().expect("clip bind");
            let kind = raw_bind.get(5).copied();
            transport
                .respond(|srv, raw, send| -> Result<(), WireError> {
                    let verified = srv.receive(&token, generation, raw)?;
                    match kind {
                        Some(3 | 9) => {
                            let (ch, reply) = verified.clipboard([0x7C; 16], TEXT_AND_FILES)?;
                            clip_ch = Some(ch);
                            send_reply(send, &reply)?;
                        }
                        _ => {
                            let (_in_ch, reply) = verified.input([0x7D; 16])?;
                            send_reply(send, &reply)?;
                        }
                    }
                    Ok(())
                })
                .expect("reply clipboard bind");
        }
        let mut clip_ch = clip_ch.unwrap();
        let offer_raw = transport.receive().expect("clipboard file offer");
        let item = clip_ch.open(&offer_raw).expect("open clipboard file offer");
        assert_eq!(item, Item::Files(vec![entry_srv]));
        let raw = transport.receive().expect("kind 7 clipboard upload");
        assert!(raw.starts_with(b"RWBN") && raw.get(5) == Some(&7));
        let _ = bind_tx.send(());
        release_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("release clipboard upload reply");
        transport
            .respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive(&token, generation, req_raw)?;
                let (_req, _ch, reply) = verified.file([0x7E; 16], expected_file, false)?;
                send_reply(send, &reply)
            })
            .expect("accept clipboard upload");
        let chunk = transport.receive().expect("clipboard upload chunk");
        assert!(chunk.starts_with(b"RWFT"));
        let _ = chunk_tx.send(());
        let _ = transport.receive();
        transport.close();
    });

    let mut rt = connect(ticket, &record, &client_id).unwrap();
    let mut sink = NoopVideoSink::default();
    drain_video_bind(&mut rt, &mut sink);
    rt.sync_file_grants(true, true);
    let access = TEXT_AND_FILES;
    rt.sync_clipboard_grant(access);
    poll_while(&mut rt, &mut sink, |rt| !rt.clipboard_file_upload_ready());
    assert!(rt.clipboard_file_upload_ready());

    let path = std::env::temp_dir().join(format!(
        "nightjar-work-clip-upload-pause-{}.bin",
        std::process::id()
    ));
    {
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&payload).unwrap();
    }
    let cancel = AtomicBool::new(false);
    let (handle, _, _) = open_and_hash_local_file(&path, &cancel).unwrap();
    let upload_id = rt.start_clipboard_upload(&entry, handle).unwrap();
    bind_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(rt.pending_file.is_some());
    assert!(rt.pause_file_transfer(upload_id));
    release_tx.send(()).unwrap();
    poll_while(&mut rt, &mut sink, |rt| rt.pending_file.is_some());
    assert!(rt.pending_file.is_none());
    assert!(rt.file_transfers[&upload_id].transfer.is_some());
    assert_eq!(
        rt.file_transfers[&upload_id].status,
        TransferStatus::PausedResumable
    );
    assert!(rt.file_transfers[&upload_id].user_paused);
    rt.pump_file_transfers();
    assert!(
        chunk_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "paused clipboard upload must not send chunks before resume"
    );
    rt.resume_file_transfer(upload_id, true).unwrap();
    assert_eq!(
        rt.file_transfers[&upload_id].status,
        TransferStatus::InProgress
    );
    assert!(!rt.file_transfers[&upload_id].user_paused);
    chunk_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("explicit resume must send clipboard upload chunk");
    let _ = rt.handle_disconnect(&mut sink);
    server_thread.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn pending_file_cancels_overflow_fails_closed_without_evicting_oldest() {
    let id = test_client_identity();
    let record = test_record(id.certificate_pem());
    let mut rt = WorkSessionRuntime::open_from_ticket(
        1,
        test_ticket(),
        &record,
        &id,
        FakeWindowBackend::default(),
    )
    .unwrap();
    for i in 0..MAX_PENDING_FILE_CANCELS {
        let mut stream = [0u8; 16];
        stream[0] = i as u8;
        stream[15] = 0xA0;
        assert!(rt.queue_pending_file_cancel(stream));
    }
    assert_eq!(rt.pending_file_cancels.len(), MAX_PENDING_FILE_CANCELS);
    assert!(!rt.pending_file_cancels_overflowed);
    assert!(!rt.needs_transport_reset());

    // Duplicate of an already-queued stream succeeds without overflowing.
    let mut first_id = [0u8; 16];
    first_id[0] = 0;
    first_id[15] = 0xA0;
    assert!(rt.queue_pending_file_cancel(first_id));
    assert!(!rt.pending_file_cancels_overflowed);

    // 65th distinct stream fails closed: keeps index 0 intact and latches overflow/reset.
    let overflow_id = [0xFF; 16];
    assert!(!rt.queue_pending_file_cancel(overflow_id));
    assert_eq!(rt.pending_file_cancels.len(), MAX_PENDING_FILE_CANCELS);
    assert_eq!(
        rt.pending_file_cancels[0], first_id,
        "oldest unretired host stream ID must never be silently evicted"
    );
    assert!(rt.pending_file_cancels_overflowed);
    assert!(rt.needs_transport_reset());

    // Non-resumable teardown clears both queue and overflow latch cleanly.
    let mut sink = NoopVideoSink::default();
    let _ = rt.handle_revocation(LossReason::Revoked, &mut sink);
    assert!(rt.pending_file_cancels.is_empty());
    assert!(!rt.pending_file_cancels_overflowed);
    assert!(!rt.needs_transport_reset());
}
