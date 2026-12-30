//! Unit tests for [`ControlSession`] lifecycle, RFI/IDR video feedback, host events and
//! connection status.

mod extensions;
mod fec;
mod stream_dvr;

use super::*;
use crate::control::negotiation::encryption;
use rubylight_protocol::control::{
    ClockSyncReply, HostTiming, HostTimingExtra, HOST_TIMING_EXTENDED_MAX_RECORDS,
};
use rubylight_wire::packet;

const KEY: Key = *b"0011223344556677";

fn rubylight() -> HostCapabilities {
    HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 3,
        encryption_enabled: encryption::CONTROL_V2,
        control_messages: vec![
            0x5530, 0x5531, 0x5532, 0x5534, 0x5535, 0x5536, 0x5537, 0x5538, 0x553D, 0x5540,
        ],
        client_roaming: false,
        direct_input: false,
        progress_ping: false,
        cursor_shape_large: false,
        cursor_state: false,
    }
}

fn session(options: SessionOptions) -> ControlSession {
    ControlSession::new(rubylight(), &KEY, options)
}

/// Opens everything queued as the host would.
fn host_reads(session: &mut ControlSession) -> Vec<(u8, Delivery, u16, Vec<u8>)> {
    std::iter::from_fn(|| session.poll_transmit())
        .map(|out| {
            let (_, kind, payload) =
                packet::decrypt_control(&KEY, &out.datagram, true).unwrap();
            (out.channel, out.delivery, kind, payload)
        })
        .collect()
}

fn from_host(seq: u32, kind: u16, payload: &[u8]) -> Vec<u8> {
    packet::encrypted_control(&KEY, seq, kind, payload, true).unwrap()
}

#[test]
fn start_sends_start_messages_then_pings() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    assert_eq!(s.poll(t0), None, "nothing before start");
    s.start(t0);
    assert_eq!(s.poll(t0), Some(t0 + PERIODIC_PING_INTERVAL));
    let sent = host_reads(&mut s);
    let kinds: Vec<u16> = sent.iter().map(|m| m.2).collect();
    assert_eq!(kinds, [0x0302, 0x0307, 0x0200]);
    assert_eq!(
        sent[2],
        (0, Delivery::Reliable, 0x0200, vec![4, 0, 0, 0, 0, 0, 0, 0])
    );
    assert_eq!(
        s.poll(t0 + Duration::from_millis(50)),
        Some(t0 + PERIODIC_PING_INTERVAL)
    );
    assert!(host_reads(&mut s).is_empty());
    s.poll(t0 + PERIODIC_PING_INTERVAL);
    assert_eq!(host_reads(&mut s).len(), 1);
}

#[test]
fn progress_ping_requires_an_offer_and_a_received_frame() {
    for offered in [false, true] {
        let mut caps = rubylight();
        caps.progress_ping = offered;
        let mut s = ControlSession::new(caps, &KEY, SessionOptions::default());
        let now = Instant::now();
        s.start(now);
        s.poll(now);
        assert_eq!(host_reads(&mut s)[2].3, [4, 0, 0, 0, 0, 0, 0, 0]);
        // Even a partial newer frame proves the video path is making progress.
        s.frame_seen(0x12345678, now);
        s.poll(now + PERIODIC_PING_INTERVAL);
        let wire = if offered {
            vec![4, 0, 0x78, 0x56, 0x34, 0x12, b'R', 1]
        } else {
            vec![4, 0, 0, 0, 0, 0, 0, 0]
        };
        assert_eq!(host_reads(&mut s), [(0, Delivery::Reliable, 0x0200, wire)]);
        if offered {
            // A decoder backlog suppresses only the progress sample, never the
            // heartbeat or the real frame number used by loss and IDR tracking.
            s.video_backlogged = true;
            s.frame_seen(0x12345679, now + PERIODIC_PING_INTERVAL);
            s.poll(now + PERIODIC_PING_INTERVAL * 2);
            assert_eq!(
                host_reads(&mut s),
                [(0, Delivery::Reliable, 0x0200, vec![4, 0, 0, 0, 0, 0, 0, 0])]
            );
            assert_eq!(s.last_seen_frame, 0x12345679);
            s.video_backlogged = false;
            s.frame_seen(0x1234567a, now + PERIODIC_PING_INTERVAL * 2);
            s.poll(now + PERIODIC_PING_INTERVAL * 3);
            assert_eq!(
                rubylight_protocol::control::ping_frame(&host_reads(&mut s)[0].3),
                Some(0x1234567a)
            );
        }
    }
}

#[test]
fn rfi_batches_ranges_and_idr_supersedes_them() {
    let mut s = session(SessionOptions {
        reference_frame_invalidation: true,
        ..Default::default()
    });
    let t0 = Instant::now();
    s.start(t0);
    s.poll(t0);
    host_reads(&mut s);

    // Consecutive invalidations coalesce, while an LTR acknowledgement splits them so an
    // invalidation never reorders past or swallows an acknowledged reference frame.
    s.frame_loss(10, 11);
    s.frame_loss(12, 12);
    s.frame_complete(13, true);
    s.frame_loss(14, 15);
    s.frame_loss(16, 17);
    s.poll(t0);
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0].2, 0x0301);
    assert_eq!(&sent[0].3[..4], &10u32.to_le_bytes());
    assert_eq!(&sent[0].3[8..12], &12u32.to_le_bytes());
    assert_eq!((sent[1].0, sent[1].2), (channel::URGENT, 0x0350));
    assert_eq!(&sent[1].3[..4], &13u32.to_le_bytes());
    assert_eq!(sent[2].2, 0x0301);
    assert_eq!(&sent[2].3[..4], &14u32.to_le_bytes());
    assert_eq!(&sent[2].3[8..12], &17u32.to_le_bytes());

    // Wrap-safe u32 ordering: ranges crossing u32::MAX..=0 stay valid and coalesce cleanly.
    s.frame_loss(u32::MAX - 1, u32::MAX);
    s.frame_loss(0, 1);
    s.poll(t0);
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2, 0x0301);
    assert_eq!(&sent[0].3[..4], &(u32::MAX - 1).to_le_bytes());
    assert_eq!(&sent[0].3[8..12], &1u32.to_le_bytes());

    // A genuinely reversed range still falls back to IDR.
    s.frame_loss(5, 4);
    s.poll(t0);
    assert_eq!(
        host_reads(&mut s).iter().map(|m| m.2).collect::<Vec<_>>(),
        [0x0302]
    );

    s.frame_loss(20, 21);
    s.request_idr_frame();
    s.poll(t0);
    let sent = host_reads(&mut s);
    assert_eq!(sent.iter().map(|m| m.2).collect::<Vec<_>>(), [0x0302]);

    for frame in 0..REFERENCE_FRAME_QUEUE_BOUND as u32 + 1 {
        s.frame_loss(frame, frame);
    }
    s.poll(t0);
    assert_eq!(
        host_reads(&mut s).iter().map(|m| m.2).collect::<Vec<_>>(),
        [0x0302]
    );
}

#[test]
fn without_rfi_loss_requests_idr_and_ltr_acks_are_refused() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    s.poll(t0);
    host_reads(&mut s);
    s.frame_loss(3, 4);
    s.frame_complete(5, true);
    s.poll(t0);
    assert_eq!(
        host_reads(&mut s).iter().map(|m| m.2).collect::<Vec<_>>(),
        [0x0302]
    );
    assert_eq!(
        s.send(ClientMessage::LtrFrameAck { frame: 1 }),
        Err(SendError::Unsupported)
    );
}

#[test]
fn host_messages_become_events() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, kind, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, kind, payload))
            .unwrap();
    };
    feed(&mut s, 0x010b, &[0, 0, 0, 0, 1, 0, 2, 0, 3, 0]);
    feed(&mut s, 0x5500, &[1, 0, 4, 0, 5, 0]);
    let mut hdr = vec![1];
    hdr.extend_from_slice(&[0x10, 0x27].repeat(12));
    feed(&mut s, 0x010e, &hdr);
    let timing = HostTiming {
        frame: 5,
        host_us: 100,
        queue_us: 10,
        encode_us: 50,
        send_us: 20,
    };
    feed(&mut s, 0x5536, &HostTiming::encode_report(&[timing]));
    let reply = ClockSyncReply {
        sequence: 1,
        client_us: 42,
        host_receive_us: 1000,
        host_send_us: 1010,
    };
    feed(&mut s, 0x5537, &reply.encode());
    // Not requested yet: dropped.
    feed(&mut s, 0x5541, &[1, 0, 0, 0, 0, 0, 0, 0]);
    s.send(ClientMessage::CursorShapeRequest {
        enabled: true,
        want_position: false,
        want_state: false,
    })
    .unwrap();
    feed(&mut s, 0x5541, &[1, 0, 0, 0, 0, 0, 0, 0]);
    let pcm = crate::control::haptics::encode(0, 9, &[1; 8]).unwrap();
    feed(&mut s, 0x5601, &pcm);
    feed(&mut s, 0x5533, &pcm);

    let events = s.take_events();
    assert_eq!(
        events[0],
        ControlEvent::Rumble {
            controller: 1,
            low_frequency: 2,
            high_frequency: 3
        }
    );
    assert_eq!(
        events[1],
        ControlEvent::RumbleTriggers {
            controller: 1,
            left: 4,
            right: 5
        }
    );
    let ControlEvent::HdrMode {
        enabled: true,
        metadata: Some(metadata),
    } = events[2]
    else {
        panic!("{:?}", events[2]);
    };
    assert_eq!(metadata.max_display_luminance, 10_000);
    assert!(s.hdr_enabled() && s.hdr_metadata().is_some());
    assert_eq!(events[3], ControlEvent::HostTiming(vec![(timing, None)]));
    assert_eq!(
        events[4],
        ControlEvent::ClockSync {
            reply,
            received: t0
        }
    );
    assert_eq!(
        events[5],
        ControlEvent::CursorShape(events::CursorShape::Hide)
    );
    assert!(matches!(&events[6], ControlEvent::ControllerHaptics(p) if p.sequence == 9));
    assert!(matches!(&events[7], ControlEvent::ControllerSpeaker(p) if p.frames() == 2));
    assert_eq!(events.len(), 8);
}

#[test]
fn steam_controller_messages_become_events_only_from_sunshine_hosts() {
    use rubylight_protocol::steam_controller::{
        SteamHaptic, SteamSettings, STEAM_SETTINGS_LOAD_DEFAULTS,
    };
    let haptic = SteamHaptic::new(2, &[0x81, 1, 2, 3]).unwrap();
    let settings = SteamSettings::new(2, STEAM_SETTINGS_LOAD_DEFAULTS, &[]).unwrap();
    let t0 = Instant::now();
    let feed = |s: &mut ControlSession| {
        s.handle_datagram(t0, &from_host(1, 0x5504, &haptic.encode()))
            .unwrap();
        s.handle_datagram(t0, &from_host(2, 0x5505, &settings.encode()))
            .unwrap();
    };

    let mut s = session(SessionOptions::default());
    s.start(t0);
    feed(&mut s);
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::SteamHaptic(haptic),
            ControlEvent::SteamSettings(settings)
        ]
    );

    let mut gfe = ControlSession::new(
        HostCapabilities {
            app_version: [7, 1, 431, 0],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    gfe.start(t0);
    feed(&mut gfe);
    assert!(gfe.take_events().is_empty());
}

#[test]
fn sunshine_player_lights_are_no_broken_steam_haptics() {
    use rubylight_protocol::steam_controller::{SteamError, SteamHaptic};
    let t0 = Instant::now();
    let mut s = session(SessionOptions::default());
    s.start(t0);
    // Sunshine's `control_set_player_leds_t`: controller 1, light 1 on, light 2 flashing.
    s.handle_datagram(t0, &from_host(1, 0x5504, &[1, 0, 0b0001, 0b0010]))
        .unwrap();
    assert!(s.take_events().is_empty());

    // Vibepollo's report under the same number still arrives, and a cut one is still named.
    let haptic = SteamHaptic::new(1, &[0x80, 0x10]).unwrap();
    s.handle_datagram(t0, &from_host(2, 0x5504, &haptic.encode()))
        .unwrap();
    s.handle_datagram(t0, &from_host(3, 0x5504, &haptic.encode()[..5]))
        .unwrap();
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::SteamHaptic(haptic),
            ControlEvent::SteamRejected {
                message_type: 0x5504,
                error: SteamError::Short { len: 5 }
            }
        ]
    );
}

#[test]
fn extended_host_timing_reports_keep_their_extension() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    let record = |frame| HostTiming {
        frame,
        host_us: 900,
        queue_us: 300,
        encode_us: 200,
        send_us: 100,
    };
    let extra = HostTimingExtra {
        presented_at_us: 5_000_000_123,
        capture_us: 100,
        convert_us: 150,
    };
    let full = vec![(record(7), extra); HOST_TIMING_EXTENDED_MAX_RECORDS];
    let report = HostTiming::encode_report_with(&full);
    assert_eq!(report.len(), 616);
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x5536, payload))
            .unwrap();
    };
    feed(&mut s, &report);
    // A v1 report has no extension; one with capture and convert past queue loses it.
    feed(&mut s, &HostTiming::encode_report(&[record(8)]));
    let bad = HostTimingExtra {
        capture_us: 200,
        convert_us: 200,
        ..extra
    };
    feed(&mut s, &HostTiming::encode_report_with(&[(record(9), bad)]));
    // The widest report the decoder takes is 32 records with 16 extra bytes each (1156 bytes),
    // so a host's record cap can rise; past 17 records the extension is not used.
    let mut widest = HostTiming::encode_report(&[record(10); 32]);
    widest[2] = 16;
    widest.resize(4 + 32 * 36, 0);
    feed(&mut s, &widest);

    let events = s.take_events();
    let ControlEvent::HostTiming(records) = &events[0] else {
        panic!("{:?}", events[0]);
    };
    assert_eq!(records.len(), 17);
    assert!(records.iter().all(|r| *r == (record(7), Some(extra))));
    assert_eq!(events[1], ControlEvent::HostTiming(vec![(record(8), None)]));
    assert_eq!(events[2], ControlEvent::HostTiming(vec![(record(9), None)]));
    // Over 17 records the base records stay and the extension is dropped.
    let ControlEvent::HostTiming(records) = &events[3] else {
        panic!("{:?}", events[3]);
    };
    assert_eq!(records.len(), 32);
    assert!(records.iter().all(|r| *r == (record(10), None)));
}

#[test]
fn termination_ends_the_session_once() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    s.frame_seen(1, t0);
    s.handle_datagram(t0, &from_host(1, 0x0109, &0x8003_0023u32.to_be_bytes()))
        .unwrap();
    assert_eq!(s.terminated(), Some(0));
    s.disconnected();
    assert_eq!(s.take_events(), [ControlEvent::Terminated { error: 0 }]);
    assert_eq!(
        s.send(ClientMessage::RequestIdrFrame),
        Err(SendError::Stopped)
    );
    assert_eq!(s.poll(t0), None);

    let mut early = session(SessionOptions::default());
    early
        .handle_datagram(t0, &from_host(1, 0x0109, &0x8003_0023u32.to_be_bytes()))
        .unwrap();
    assert_eq!(early.terminated(), Some(-102));
    let mut silent = session(SessionOptions::default());
    silent.disconnected();
    assert_eq!(
        silent.take_events(),
        [ControlEvent::Terminated { error: -1 }]
    );
}

#[test]
fn a_wrong_picture_number_and_the_way_back_are_no_loss() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    let ms = |n| t0 + Duration::from_millis(n);
    s.frame_seen(1, t0);
    s.frame_seen(2, ms(3100));
    for frame in 3..=1_000u32 {
        let at = 3100 + u64::from(frame) * 8;
        if frame % 300 == 0 {
            s.frame_seen(frame + 900, ms(at));
        } else {
            s.frame_complete(frame, false);
            s.frame_seen(frame, ms(at));
        }
    }
    assert_eq!(s.take_events(), []);
}

#[test]
fn connection_status_follows_frame_loss() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    let ms = |n| t0 + Duration::from_millis(n);
    s.frame_seen(1, t0);
    s.frame_seen(2, ms(3100));
    // 40 % loss over the next interval.
    let mut frame = 2;
    for i in 0..100u32 {
        frame += 1;
        if i % 5 >= 2 {
            s.frame_complete(frame, false);
        }
        s.frame_seen(frame, ms(3100 + u64::from(i) * 30));
    }
    s.frame_seen(frame + 1, ms(6200));
    assert_eq!(
        s.take_events(),
        [ControlEvent::ConnectionStatus(ConnectionStatus::Poor)]
    );
    for i in 0..100u32 {
        frame += 1;
        s.frame_complete(frame, false);
        s.frame_seen(frame, ms(6200 + u64::from(i) * 30));
    }
    s.frame_seen(frame + 1, ms(9300));
    assert_eq!(
        s.take_events(),
        [ControlEvent::ConnectionStatus(ConnectionStatus::Okay)]
    );
}

#[test]
fn speaker_pcm_plays_only_when_asked_for_and_for_the_bound_owner() {
    use crate::control::ps_speaker::Owners;
    use rubylight_protocol::ps_speaker_pcm::SpeakerBlock;
    let block = |sequence, owner| {
        SpeakerBlock {
            controller: 1,
            generation: 3,
            sequence,
            sample_position: u64::from(sequence) * 2,
            flags: 0,
            owner,
            samples: &[2; 8],
        }
        .encode()
        .unwrap()
    };
    let speaker = |s: &mut ControlSession| -> Vec<crate::control::haptics::Pcm> {
        s.take_events()
            .into_iter()
            .filter_map(|event| match event {
                ControlEvent::ControllerSpeaker(pcm) => Some(pcm),
                _ => None,
            })
            .collect()
    };
    let t0 = Instant::now();
    let mut unasked = session(SessionOptions::default());
    unasked.start(t0);
    unasked
        .handle_datagram(t0, &from_host(1, 0x5602, &block(0, 7)))
        .unwrap();
    assert!(speaker(&mut unasked).is_empty());

    let owners = std::sync::Arc::new(Owners::default());
    let mut s = session(SessionOptions::default());
    s.set_ps_speaker(owners.clone());
    s.start(t0);
    s.handle_datagram(t0, &from_host(1, 0x5602, &block(0, 7)))
        .unwrap();
    assert!(speaker(&mut s).is_empty(), "nothing bound");
    owners.set(1, 7);
    s.handle_datagram(t0, &from_host(2, 0x5602, &block(0, 8)))
        .unwrap();
    s.handle_datagram(t0, &from_host(3, 0x5602, &block(0, 7)))
        .unwrap();
    s.handle_datagram(t0, &from_host(4, 0x5602, &block(1, 7)))
        .unwrap();
    let played = speaker(&mut s);
    assert_eq!(played.len(), 2);
    assert_eq!((played[0].controller, played[0].frames()), (1, 2));
    assert_eq!(played[1].sequence, played[0].sequence + 1);
}

#[test]
fn capture_clock_0x5510_is_gated_on_capture_timing_and_mutually_exclusive_with_fec_summaries() {
    use rubylight_protocol::capture_latency::{
        CAPTURE_CLOCK_REPLY_MESSAGE_TYPE, CaptureClockReply, CaptureClockRequest,
    };

    let t0 = Instant::now();
    // Unnegotiated: refused.
    let mut off = session(SessionOptions::default());
    off.start(t0);
    assert_eq!(
        off.send(ClientMessage::CaptureClockRequest(CaptureClockRequest {
            client_us: 1000
        })),
        Err(SendError::Unsupported)
    );

    // Negotiated capture_timing + fec_summaries: refused because 0x5510 is shared with FecSummary.
    let mut both = session(SessionOptions {
        capture_timing: true,
        fec_summaries: true,
        ..SessionOptions::default()
    });
    both.start(t0);
    assert_eq!(
        both.send(ClientMessage::CaptureClockRequest(CaptureClockRequest {
            client_us: 1000
        })),
        Err(SendError::Unsupported)
    );

    // Negotiated capture_timing without fec_summaries: sends 0x5510 and decodes 0x5511.
    let mut on = session(SessionOptions {
        capture_timing: true,
        ..SessionOptions::default()
    });
    on.start(t0);
    assert!(on
        .send(ClientMessage::CaptureClockRequest(CaptureClockRequest {
            client_us: 42_000
        }))
        .is_ok());
    let expected = CaptureClockReply {
        client_us: 42_000,
        host_receive_us: 500_000,
        host_send_us: 500_020,
    };
    let reply = expected.encode();
    on.handle_datagram(t0, &from_host(1, CAPTURE_CLOCK_REPLY_MESSAGE_TYPE, &reply))
        .unwrap();
    assert_eq!(
        on.take_events(),
        [ControlEvent::CaptureClock {
            reply: expected,
            received: t0,
        }]
    );
}

#[test]
fn out_of_order_ltr_frame_complete_queues_ack_without_regressing_last_good_frame() {
    let mut s = session(SessionOptions {
        reference_frame_invalidation: true,
        ..Default::default()
    });
    let t0 = Instant::now();
    s.start(t0);
    s.poll(t0);
    host_reads(&mut s);

    s.frame_complete(10, false);
    assert_eq!(s.last_good_frame(), 10);
    s.frame_complete(11, false);
    assert_eq!(s.last_good_frame(), 11);

    // Delayed decode_loop LTR completion for frame 10 arrives after frame 11 was reassembled:
    // must still queue 0x0350 Acknowledge(10) while keeping last_good_frame at 11.
    s.frame_complete(10, true);
    assert_eq!(s.last_good_frame(), 11);
    s.poll(t0);
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].0, sent[0].2), (channel::URGENT, 0x0350));
    assert_eq!(&sent[0].3[..4], &10u32.to_le_bytes());

    // Wraparound across u32::MAX -> 0 advances cleanly and ignores older wrap frame acks.
    let mut s_wrap = session(SessionOptions {
        reference_frame_invalidation: true,
        ..Default::default()
    });
    s_wrap.start(t0);
    s_wrap.poll(t0);
    host_reads(&mut s_wrap);
    s_wrap.frame_complete(u32::MAX, false);
    assert_eq!(s_wrap.last_good_frame(), u32::MAX);
    s_wrap.frame_complete(0, false);
    assert_eq!(s_wrap.last_good_frame(), 0);
    s_wrap.frame_complete(u32::MAX, true);
    assert_eq!(s_wrap.last_good_frame(), 0);
    s_wrap.poll(t0);
    let wrapped = host_reads(&mut s_wrap);
    assert_eq!(wrapped.len(), 1);
    assert_eq!((wrapped[0].0, wrapped[0].2), (channel::URGENT, 0x0350));
    assert_eq!(&wrapped[0].3[..4], &u32::MAX.to_le_bytes());
}

fn sent_idr(s: &mut ControlSession) -> bool {
    host_reads(s).iter().any(|m| m.2 == 0x0302)
}

#[test]
fn first_loss_is_immediate_and_retries_wake_at_the_deadline() {
    let interval = Duration::from_millis(1500);
    let mut s = session(SessionOptions {
        idr_request_interval: interval,
        ..Default::default()
    });
    let now = Instant::now();
    s.start(now);
    s.poll(now);
    host_reads(&mut s); // StartA uses the same packet type. It must not start the cooldown.

    s.frame_loss(1, 1);
    s.poll(now);
    assert!(sent_idr(&mut s));

    s.frame_seen(11, now);
    s.request_idr_frame();
    s.poll(now);
    assert!(!sent_idr(&mut s));
    s.idr_decoded(10);
    s.idr_decoded(11);
    let due = now + interval;
    assert_eq!(s.poll(due - Duration::from_millis(10)), Some(due));
    assert!(!sent_idr(&mut s));
    s.poll(due);
    assert!(sent_idr(&mut s));
    s.poll(due + interval);
    assert!(!sent_idr(&mut s));
}

#[test]
fn only_a_newer_idr_cancels_the_request_and_keeps_the_cooldown() {
    let interval = Duration::from_millis(1500);
    for failure_after_idr in [false, true] {
        let mut s = session(SessionOptions {
            idr_request_interval: interval,
            ..Default::default()
        });
        let now = Instant::now();
        s.start(now);
        s.poll(now);
        host_reads(&mut s);
        s.request_idr_frame();
        s.poll(now);
        assert!(sent_idr(&mut s));

        s.frame_seen(u32::MAX, now);
        s.request_idr_frame();
        s.poll(now);
        assert!(!sent_idr(&mut s));
        s.frame_seen(0, now);
        s.idr_decoded(0);
        if failure_after_idr {
            s.frame_seen(1, now);
            s.request_idr_frame();
        }
        s.poll(now + Duration::from_millis(50));
        assert!(!sent_idr(&mut s));
        s.poll(now + interval);
        assert_eq!(sent_idr(&mut s), failure_after_idr);
    }
}

#[test]
fn a_timer_retry_preserves_the_pending_failure_but_a_new_failure_moves_it() {
    let interval = Duration::from_millis(1500);
    for (deferred, new_failure) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut s = session(SessionOptions {
            idr_request_interval: interval,
            ..Default::default()
        });
        let now = Instant::now();
        s.start(now);
        if deferred {
            s.request_idr_frame();
            s.poll(now);
            host_reads(&mut s);
        }
        s.frame_seen(100, now);
        s.request_idr_frame();
        s.poll(now);
        assert_eq!(sent_idr(&mut s), !deferred);
        let retry = now + Duration::from_millis(500);
        s.frame_seen(500, retry);
        if new_failure {
            s.request_idr_frame();
        } else {
            s.retry_idr_frame();
        }
        s.poll(retry);
        assert!(!sent_idr(&mut s));
        s.idr_decoded(495);
        s.poll(now + interval);
        assert_eq!(sent_idr(&mut s), new_failure);
    }
}

#[test]
fn a_deferred_idr_does_not_hold_new_rfi_or_ltr_feedback() {
    let mut s = session(SessionOptions {
        reference_frame_invalidation: true,
        idr_request_interval: Duration::from_millis(1500),
        ..Default::default()
    });
    let now = Instant::now();
    s.start(now);
    s.request_idr_frame();
    s.poll(now);
    host_reads(&mut s);

    s.request_idr_frame();
    s.frame_complete(2, true);
    s.frame_loss(3, 4);
    s.request_idr_frame(); // Feedback queued before this deferred request must survive too.
    s.poll(now);
    let kinds: Vec<_> = host_reads(&mut s).iter().map(|m| m.2).collect();
    assert_eq!(kinds, [0x0350, 0x0301]);
}

#[test]
fn default_zero_idr_request_interval_stays_unthrottled() {
    let mut s = session(SessionOptions::default());
    let now = Instant::now();
    s.start(now);
    s.poll(now);
    host_reads(&mut s);
    for frame in 1..=2 {
        s.request_idr_frame();
        s.idr_decoded(frame);
        s.poll(now);
        assert!(sent_idr(&mut s));
    }
}
