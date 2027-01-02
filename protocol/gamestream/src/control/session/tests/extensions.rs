//! Unit tests for Rubylight announced control messages (USB, link notices, pipeline rates,
//! rate changes, text input, keyboard layout, clipboard sync, display caps, Frame Warp and Quick
//! Suspend).

use super::*;
use rubylight_protocol::control::{
    DisplayCaps, LinkNotice, LinkNoticeRequest, LinkReason, LinkState,
};

#[test]
fn usb_messages_need_the_hosts_announcement_both_ways() {
    use rubylight_protocol::usb::{UsbMessage, UsbReason, UsbState};
    let usb_host = || HostCapabilities {
        control_messages: vec![0x5536, 0x553A],
        ..rubylight()
    };
    let mut s = ControlSession::new(usb_host(), &KEY, SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let detach = UsbMessage::Detach { request_id: 3 };
    s.send(ClientMessage::Usb(detach.clone())).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].1, sent[0].2), (Delivery::Reliable, 0x553A));
    assert_eq!(UsbMessage::decode(&sent[0].3), Some(detach.clone()));

    let status = UsbMessage::Status {
        request_id: 3,
        state: UsbState::Detached,
        reason: UsbReason::SessionEnd,
    };
    let ready = UsbMessage::TunnelReady {
        request_id: 3,
        token: [9; 16],
    };
    let attach = UsbMessage::AttachRequest {
        request_id: 3,
        vid: 1,
        pid: 2,
        class: 3,
        speed: 2,
        busid: "1-1".into(),
        name: String::new(),
    };
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x553A, payload))
            .unwrap();
    };
    for message in [&ready, &status, &detach, &attach] {
        feed(&mut s, &message.encode().unwrap());
    }
    // Runts and attach requests (the client's own kind) are dropped.
    feed(&mut s, &[1, 1, 0, 0]);
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::Usb(ready.clone()),
            ControlEvent::Usb(status.clone()),
            ControlEvent::Usb(detach.clone()),
        ]
    );

    // A host that did not announce 0x553A is neither asked nor heard.
    let mut bare = session(SessionOptions::default());
    bare.start(t0);
    host_reads(&mut bare);
    assert_eq!(
        bare.send(ClientMessage::Usb(detach)),
        Err(SendError::Unsupported)
    );
    bare.handle_datagram(t0, &from_host(1, 0x553A, &status.encode().unwrap()))
        .unwrap();
    assert!(bare.take_events().is_empty());
}

#[test]
fn link_notices_are_requested_and_heard() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let limited = LinkNotice {
        state: LinkState::Limited,
        reason: LinkReason::Network,
        ceiling_kbps: 150_000,
        current_kbps: 75_000,
    };
    s.send(ClientMessage::LinkNoticeRequest(LinkNoticeRequest {
        enabled: true,
    }))
    .unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1, sent[0].2),
        (0, Delivery::Reliable, 0x5538)
    );
    assert_eq!(
        LinkNoticeRequest::decode(&sent[0].3),
        Some(LinkNoticeRequest { enabled: true })
    );

    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x5538, payload))
            .unwrap();
    };
    feed(&mut s, &limited.encode());
    // Fields a newer host appends are skipped; nonsense, runts and giants are dropped.
    let mut longer = limited.encode().to_vec();
    longer.extend_from_slice(&[9; 8]);
    feed(&mut s, &longer);
    let mut full = limited.encode();
    full[1] = 0;
    feed(&mut s, &full);
    feed(&mut s, &limited.encode()[..11]);
    feed(&mut s, &[0; 300]);
    let mut zero = limited.encode();
    zero[8..12].fill(0);
    feed(&mut s, &zero);
    let cleared = LinkNotice {
        state: LinkState::Full,
        reason: LinkReason::None,
        ..limited
    };
    feed(&mut s, &cleared.encode());
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::LinkNotice(limited),
            ControlEvent::LinkNotice(limited),
            ControlEvent::LinkNotice(cleared),
        ]
    );

    // A host that did not announce 0x5538 is not asked.
    let mut bare = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5536],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    assert_eq!(
        bare.send(ClientMessage::LinkNoticeRequest(LinkNoticeRequest {
            enabled: true
        })),
        Err(SendError::Unsupported)
    );
}

#[test]
fn pipeline_rates_are_requested_and_heard() {
    use rubylight_protocol::pipeline_rates::{PipelineRatesReport, PipelineRatesRequest};
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let request = PipelineRatesRequest {
        enabled: true,
        interval_ms: 1000,
    };
    s.send(ClientMessage::PipelineRatesRequest(request))
        .unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1, sent[0].2),
        (0, Delivery::Reliable, 0x553D)
    );
    assert_eq!(PipelineRatesRequest::decode(&sent[0].3), Some(request));

    let report = PipelineRatesReport {
        short_window: false,
        window_ms: 1000,
        source_mhz: 119_880,
        capture_mhz: 120_000,
        submit_mhz: 120_000,
        output_mhz: 120_000,
        repeat_mhz: 0,
        drawing_p50_us: 7_400,
        drawing_p95_us: 13_100,
    };
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x553D, payload))
            .unwrap();
    };
    feed(&mut s, &report.encode());
    // Fields a newer host appends are skipped; runts, giants and empty windows are dropped.
    let mut longer = report.encode().to_vec();
    longer.extend_from_slice(&[9; 4]);
    feed(&mut s, &longer);
    feed(&mut s, &report.encode()[..27]);
    feed(&mut s, &[1; 300]);
    let mut empty = report.encode();
    empty[4..8].fill(0);
    feed(&mut s, &empty);
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::PipelineRates(report),
            ControlEvent::PipelineRates(report),
        ]
    );

    // A host that did not announce 0x553D is not asked.
    let mut bare = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5536],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    assert_eq!(
        bare.send(ClientMessage::PipelineRatesRequest(request)),
        Err(SendError::Unsupported)
    );
}

#[test]
fn rate_changes_are_asked_and_answered_only_where_announced() {
    use rubylight_protocol::rate_change::{Outcome, RateChangeRequest, RateChangeResult, Reason};
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5530, 0x553c],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let request = RateChangeRequest {
        serial: 3,
        bitrate_kbps: 40_000,
        fps_millihz: 0,
    };
    s.send(ClientMessage::RateChange(request)).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0, sent[0].1, sent[0].2),
        (0, Delivery::Reliable, 0x553C)
    );
    assert_eq!(RateChangeRequest::decode(&sent[0].3), Some(request));
    // A request that asks for nothing is the query for the stream's bitrate and rate: sent.
    let query = RateChangeRequest::query(4);
    s.send(ClientMessage::RateChange(query)).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].1, sent[0].2), (Delivery::Reliable, 0x553C));
    assert_eq!(RateChangeRequest::decode(&sent[0].3), Some(query));
    // A rate past the protocol's limits is not sent.
    for invalid in [(40_000, 9_999), (0, 500_001)] {
        assert_eq!(
            s.send(ClientMessage::RateChange(RateChangeRequest {
                serial: 4,
                bitrate_kbps: invalid.0,
                fps_millihz: invalid.1,
            })),
            Err(SendError::Invalid)
        );
    }

    let result = RateChangeResult {
        serial: 3,
        bitrate_kbps: 30_000,
        fps_millihz: 60_000,
        bitrate: Outcome::clamped(Reason::HostLimit),
        fps: Outcome::UNCHANGED,
        own_kbps: 0,
    };
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x553C, payload))
            .unwrap();
    };
    feed(&mut s, &result.encode());
    // Fields a newer host appends are skipped; runts, giants and unknown statuses are
    // dropped.
    let mut longer = result.encode().to_vec();
    longer.extend_from_slice(&[9; 4]);
    feed(&mut s, &longer);
    feed(&mut s, &result.encode()[..19]);
    feed(&mut s, &[1; 300]);
    let mut unknown = result.encode();
    unknown[16] = 9;
    feed(&mut s, &unknown);
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::RateChange(result),
            ControlEvent::RateChange(result)
        ]
    );

    // A host that did not announce 0x553C, as for a launch without `rlRateChange=1`, is
    // neither asked nor heard.
    let mut bare = session(SessionOptions::default());
    bare.start(t0);
    host_reads(&mut bare);
    assert_eq!(
        bare.send(ClientMessage::RateChange(request)),
        Err(SendError::Unsupported)
    );
    bare.handle_datagram(t0, &from_host(1, 0x553C, &result.encode()))
        .unwrap();
    assert!(bare.take_events().is_empty());
}

#[test]
fn screen_changes_are_asked_and_answered_only_where_announced() {
    use rubylight_protocol::screen_change::{Outcome, Panel, Reason, Request};
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5532, 0x555E],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let select = Request::Select {
        sequence: 1,
        panel: Panel::B,
        width: 2448,
        height: 1848,
    };
    let cancel = Request::Cancel { sequence: 2 };
    for request in [select, cancel] {
        s.send(ClientMessage::ScreenChange(request)).unwrap();
    }
    // Reliable, on one channel and in the order asked.
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 2);
    for (message, request) in sent.iter().zip([select, cancel]) {
        assert_eq!(
            (message.0, message.1, message.2),
            (0, Delivery::Reliable, 0x555E)
        );
        assert_eq!(Request::decode(&message.3), Some(request));
    }
    // What the host would drop does not go out.
    for bad in [
        Request::Cancel { sequence: 0 },
        Request::Select {
            sequence: 3,
            panel: Panel::A,
            width: 0,
            height: 1248,
        },
    ] {
        assert_eq!(
            s.send(ClientMessage::ScreenChange(bad)),
            Err(SendError::Invalid)
        );
    }

    let outcome = Outcome {
        sequence: 1,
        reason: Reason::Applied,
        display: Some((Panel::B, 2448, 1848)),
    };
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x555E, payload))
            .unwrap();
    };
    feed(&mut s, &outcome.encode());
    // The client's own kind, a runt and a longer message are no results.
    feed(&mut s, &select.encode());
    feed(&mut s, &outcome.encode()[..11]);
    let mut longer = outcome.encode().to_vec();
    longer.push(0);
    feed(&mut s, &longer);
    assert_eq!(s.take_events(), [ControlEvent::ScreenChange(outcome)]);

    // A host that did not announce it, as for a launch that did not ask, is neither asked nor
    // heard, whatever else it takes.
    let mut bare = session(SessionOptions::default());
    bare.start(t0);
    host_reads(&mut bare);
    for request in [select, cancel] {
        assert_eq!(
            bare.send(ClientMessage::ScreenChange(request)),
            Err(SendError::Unsupported)
        );
    }
    assert!(host_reads(&mut bare).is_empty());
    bare.handle_datagram(t0, &from_host(1, 0x555E, &outcome.encode()))
        .unwrap();
    assert!(bare.take_events().is_empty());
}

#[test]
fn text_input_is_requested_and_heard_and_the_layout_reported() {
    use rubylight_protocol::keyboard_layout::{KeyboardLayout, LayoutSource};
    use rubylight_protocol::text_input::{
        InputType, NoticeKind, TextInputNotice, TextInputRequest,
    };
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5530, 0x553b, 0x553e],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let request = TextInputRequest {
        notices: true,
        surrounding_text: false,
        element_ids: false,
        field_rect: false,
        max_text: 0,
    };
    let layout = KeyboardLayout {
        source: LayoutSource::Bcp47,
        klid: 0,
        tag: "de-DE".into(),
    };
    s.send(ClientMessage::TextInputRequest(request)).unwrap();
    s.send(ClientMessage::KeyboardLayout(layout.clone()))
        .unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 2);
    assert_eq!((sent[0].1, sent[0].2), (Delivery::Reliable, 0x553b));
    assert_eq!(TextInputRequest::decode(&sent[0].3), Some(request));
    assert_eq!((sent[1].1, sent[1].2), (Delivery::Reliable, 0x553e));
    assert_eq!(KeyboardLayout::decode(&sent[1].3), Some(layout));
    // A tag that cannot be sent is refused before it goes out.
    assert_eq!(
        s.send(ClientMessage::KeyboardLayout(KeyboardLayout {
            source: LayoutSource::Bcp47,
            klid: 0,
            tag: "x".repeat(65),
        })),
        Err(SendError::Invalid)
    );

    let raise = TextInputNotice {
        kind: NoticeKind::Raise,
        input_type: InputType::Email,
        sensitive: false,
        no_autocorrect: true,
        no_autocapitalize: true,
        enter_action: false,
        serial: 1,
        selection_start: 0,
        selection_end: 0,
        text: String::new(),
        element: 0,
        rect: None,
    };
    let lower = TextInputNotice {
        kind: NoticeKind::Lower,
        input_type: InputType::Text,
        serial: 2,
        ..raise.clone()
    };
    let mut seq = 0;
    let mut feed = |s: &mut ControlSession, payload: &[u8]| {
        seq += 1;
        s.handle_datagram(t0, &from_host(seq, 0x553b, payload))
            .unwrap();
    };
    feed(&mut s, &raise.encode().unwrap());
    // Runts and broken notices are dropped.
    feed(&mut s, &raise.encode().unwrap()[..15]);
    let mut broken = raise.encode().unwrap();
    broken[1] = 9;
    feed(&mut s, &broken);
    feed(&mut s, &lower.encode().unwrap());
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::TextInput(raise),
            ControlEvent::TextInput(lower)
        ]
    );

    // A host that did not announce them is not asked, and hears no layout.
    let mut bare = session(SessionOptions::default());
    assert_eq!(
        bare.send(ClientMessage::TextInputRequest(request)),
        Err(SendError::Unsupported)
    );
    assert_eq!(
        bare.send(ClientMessage::KeyboardLayout(KeyboardLayout {
            source: LayoutSource::Klid,
            klid: 0x0407,
            tag: String::new(),
        })),
        Err(SendError::Unsupported)
    );
}

#[test]
fn clipboard_frames_go_both_ways_only_once_announced() {
    use crate::control::clipboard_sync::{ClipboardItem, ClipboardSync, Local};
    use rubylight_protocol::clipboard_sync::{Frame, KIND_TEXT};
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5530, 0x5508],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let mut sync = ClipboardSync::new(false);
    s.send(sync.hello()).unwrap();
    let Local::Send(copy) = sync.local(ClipboardItem::Text("hi".into()), t0) else {
        panic!();
    };
    s.send(copy).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 2);
    for message in &sent {
        assert_eq!(
            (message.0, message.1, message.2),
            (
                rubylight_protocol::control::BULK_CHANNEL,
                Delivery::Reliable,
                0x5508
            )
        );
    }
    assert!(Frame::decode(&sent[0].3).unwrap().is_hello());
    let frame = Frame::decode(&sent[1].3).unwrap();
    assert_eq!(
        (frame.kind, frame.payload.as_slice()),
        (KIND_TEXT, &b"hi"[..])
    );

    let pc = Frame {
        kind: KIND_TEXT,
        token: 9,
        payload: b"pc".to_vec(),
    };
    s.handle_datagram(t0, &from_host(1, 0x5508, &pc.encode().unwrap()))
        .unwrap();
    s.handle_datagram(t0, &from_host(2, 0x5508, &[2, 1, 0]))
        .unwrap();
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::ClipboardSync(pc.clone()),
            ControlEvent::ClipboardSyncRejected(3)
        ]
    );

    // A host that did not offer it, as one the launch did not ask, neither hears nor
    // sends frames.
    let mut bare = session(SessionOptions::default());
    assert_eq!(bare.send(sync.hello()), Err(SendError::Unsupported));
    bare.handle_datagram(t0, &from_host(1, 0x5508, &pc.encode().unwrap()))
        .unwrap();
    assert_eq!(bare.take_events(), []);
}

#[test]
fn quick_suspend_goes_both_ways_only_once_announced() {
    use rubylight_protocol::quick_suspend::{
        ClientRequest, HostState, Message, Name, Op, Reason, State,
    };
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5530, 0x554B],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let request = ClientRequest {
        flags: 0,
        request_id: 5,
        op: Op::Suspend,
    };
    s.send(ClientMessage::QuickSuspend(request)).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].1, sent[0].2), (Delivery::Reliable, 0x554B));
    assert_eq!(Message::decode(&sent[0].3), Some(Message::Request(request)));

    let refused = HostState {
        flags: 0,
        request_id: 5,
        state: State::Refused,
        reason: Reason::AntiCheatDetected,
        suspended_count: 0,
        suspended_since_unix_ms: 0,
        anti_cheat: Name::new("Easy Anti-Cheat"),
    };
    let resumed_elsewhere = HostState {
        request_id: 0,
        state: State::Ready,
        reason: Reason::None,
        anti_cheat: Name::default(),
        ..refused
    };
    for (n, state) in [(1, refused), (2, resumed_elsewhere)] {
        let (frame, len) = state.encode();
        s.handle_datagram(t0, &from_host(n, 0x554B, &frame[..len]))
            .unwrap();
    }
    // A request echoed back and a short frame are no state.
    s.handle_datagram(t0, &from_host(3, 0x554B, &request.encode()))
        .unwrap();
    s.handle_datagram(t0, &from_host(4, 0x554B, &[1, 2, 0]))
        .unwrap();
    assert_eq!(
        s.take_events(),
        [
            ControlEvent::QuickSuspend(refused),
            ControlEvent::QuickSuspend(resumed_elsewhere)
        ]
    );

    // A host with Quick Suspend off announces nothing: nothing goes out, nothing comes in.
    let mut bare = session(SessionOptions::default());
    assert_eq!(
        bare.send(ClientMessage::QuickSuspend(request)),
        Err(SendError::Unsupported)
    );
    let (frame, len) = refused.encode();
    bare.handle_datagram(t0, &from_host(1, 0x554B, &frame[..len]))
        .unwrap();
    assert_eq!(bare.take_events(), []);
}

#[test]
fn launch_curtain_states_are_heard_only_once_announced() {
    use rubylight_protocol::launch_curtain::{CurtainState, Phase, PromptKind};
    let state = CurtainState {
        phase: Phase::AttentionNeeded,
        flags: 0x08,
        prompt: PromptKind::Update,
        sequence: 3,
        elapsed_ms: 4_000,
        launcher: "steam".into(),
        title: "Steam - Updating".into(),
        download: None,
        reason: String::new(),
    };
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5530, 0x5548],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let frame = state.encode().unwrap();
    s.handle_datagram(t0, &from_host(1, 0x5548, &frame))
        .unwrap();
    // A short frame and one of version 0 are no state.
    s.handle_datagram(t0, &from_host(2, 0x5548, &frame[..10]))
        .unwrap();
    let mut zero = frame.clone();
    zero[0] = 0;
    s.handle_datagram(t0, &from_host(3, 0x5548, &zero)).unwrap();
    assert_eq!(
        s.take_events(),
        [ControlEvent::LaunchCurtain(state.clone())]
    );

    // A launch that did not ask hears nothing, even if the host sends it.
    let mut bare = session(SessionOptions::default());
    bare.handle_datagram(t0, &from_host(1, 0x5548, &frame))
        .unwrap();
    assert_eq!(bare.take_events(), []);
}

#[test]
fn rubylight_messages_need_announcement() {
    let mut s = session(SessionOptions::default());
    let caps = DisplayCaps {
        hdr: true,
        max_centinits: 100_000,
        max_average_centinits: 50_000,
        min_decimillinits: 5,
    };
    s.send(ClientMessage::DisplayCaps(caps)).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!(sent[0].2, 0x5531);
    assert_eq!(DisplayCaps::decode(&sent[0].3), Some(caps));

    let mut bare = ControlSession::new(
        HostCapabilities {
            control_messages: vec![],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    assert_eq!(
        bare.send(ClientMessage::DisplayCaps(caps)),
        Err(SendError::Unsupported)
    );
    assert_eq!(
        bare.send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: false,
            want_state: false,
        }),
        Err(SendError::Unsupported)
    );
    assert!(!bare.cursor_shapes_requested());

    let mut gfe = ControlSession::new(
        HostCapabilities {
            app_version: [7, 1, 431, 0],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    assert_eq!(
        gfe.send(ClientMessage::ServerCommand(vec![1])),
        Err(SendError::Unsupported)
    );
    gfe.send(ClientMessage::RequestIdrFrame).unwrap();
    let out = gfe.poll_transmit().unwrap();
    assert_eq!((out.channel, out.delivery), (0, Delivery::Reliable));

    let seq = s.send_clock_sync_probe(42).unwrap();
    assert_eq!(seq, 1);
    let sent = host_reads(&mut s);
    assert_eq!(sent[0].1, Delivery::Unsequenced);
    assert_eq!(
        ClockSyncRequest::decode(&sent[0].3),
        Some(ClockSyncRequest {
            sequence: 1,
            client_us: 42
        })
    );
}

#[test]
fn frame_warp_goes_only_to_a_host_that_announced_the_meta() {
    use rubylight_protocol::frame_warp::FrameWarpRequest;
    use rubylight_protocol::frame_warp_v2::RequestV2;
    let request = RequestV2::new(FrameWarpRequest {
        enabled: true,
        controller: None,
        mask_max_width: 64,
        lens: true,
    });
    let with = |ids: &[u16]| {
        ControlSession::new(
            HostCapabilities {
                control_messages: ids.to_vec(),
                ..rubylight()
            },
            &KEY,
            SessionOptions::default(),
        )
    };
    // A host before 7.0 announced 0x5543 to 0x5546 but not the meta: nothing goes out, and the
    // stream runs without Frame Warp.
    let mut older = with(&[0x5543, 0x5544, 0x5545, 0x5546]);
    assert_eq!(
        older.send(ClientMessage::FrameWarpRequest(request)),
        Err(SendError::Unsupported)
    );
    assert!(older.poll_transmit().is_none());
    older.send(ClientMessage::RequestIdrFrame).unwrap();
    assert!(older.poll_transmit().is_some(), "the stream goes on");
    // A 7.0 host gets the twelve-byte request.
    let mut current = with(&[0x5543, 0x5544, 0x5545, 0x5546, 0x5549]);
    current
        .send(ClientMessage::FrameWarpRequest(request))
        .unwrap();
    let sent = host_reads(&mut current);
    assert_eq!(sent[0].2, 0x5543);
    assert_eq!(sent[0].3.len(), 12);
    assert_eq!(RequestV2::decode(&sent[0].3), Some(request));
}

#[test]
fn cursor_position_needs_0x5542_and_drops_stale_sequences() {
    use rubylight_protocol::cursor_shape::CursorPosition;
    let t0 = Instant::now();
    let mut host_seq = 0;
    let mut feed = |s: &mut ControlSession, kind: u16, payload: &[u8]| {
        host_seq += 1;
        s.handle_datagram(t0, &from_host(host_seq, kind, payload))
            .unwrap();
    };
    let with = |ids: &[u16]| {
        ControlSession::new(
            HostCapabilities {
                control_messages: ids.to_vec(),
                ..rubylight()
            },
            &KEY,
            SessionOptions::default(),
        )
    };
    let mut v1_host = with(&[0x5540]);
    assert_eq!(
        v1_host.send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: true,
            want_state: false,
        }),
        Err(SendError::Unsupported)
    );
    v1_host
        .send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: false,
            want_state: false,
        })
        .unwrap();
    // A version 1 host accepts at most 96 px a side, so the enable stays within it.
    let sent = host_reads(&mut v1_host);
    assert_eq!(sent[0].2, 0x5540);
    assert_eq!(sent[0].3, [1, 1, 96, 0]);
    // The pre-version-2 host decoder, 1..=96 only, takes these bytes and would reject 127.
    let legacy_decode = |data: &[u8]| {
        let max = u16::from_le_bytes([data[2], data[3]]);
        (1..=96).contains(&max).then_some(max)
    };
    assert_eq!(legacy_decode(&sent[0].3), Some(96));
    assert_eq!(legacy_decode(&[1, 1, 127, 0]), None);
    assert_eq!(
        rubylight_protocol::cursor_shape::CursorShapeRequest::decode(&sent[0].3),
        Some(rubylight_protocol::cursor_shape::CursorShapeRequest {
            enabled: true,
            max_edge: 96,
            want_position: false,
            want_state: false,
        })
    );
    let pos1 = CursorPosition {
        visible: true,
        x_norm: 1000,
        y_norm: 2000,
        seq: 1,
    };
    // v1 session did not opt into positions: dropped.
    feed(&mut v1_host, 0x5542, &pos1.encode());
    assert!(v1_host.take_events().is_empty());

    let mut v2_host = with(&[0x5540, 0x5542]);
    v2_host
        .send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: true,
            want_state: false,
        })
        .unwrap();
    let sent = host_reads(&mut v2_host);
    assert_eq!(sent[0].2, 0x5540);
    assert_eq!(sent[0].3, [2, 1, 96, 0, 1]);

    // A host that advertised CursorShapeVersion 2 takes the 127 px edge.
    let mut large = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5540],
            cursor_shape_large: true,
            cursor_state: false,
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    large
        .send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: false,
            want_state: false,
        })
        .unwrap();
    let sent = host_reads(&mut large);
    assert_eq!(sent[0].3, [1, 1, 127, 0]);
    assert_eq!(
        rubylight_protocol::cursor_shape::CursorShapeRequest::decode(&sent[0].3),
        Some(rubylight_protocol::cursor_shape::CursorShapeRequest {
            enabled: true,
            max_edge: 127,
            want_position: false,
            want_state: false,
        })
    );

    let pos5 = CursorPosition {
        visible: true,
        x_norm: 32000,
        y_norm: 16000,
        seq: 5,
    };
    let stale = CursorPosition {
        visible: true,
        x_norm: 100,
        y_norm: 200,
        seq: 4,
    };
    let pos6 = CursorPosition {
        visible: false,
        x_norm: 32000,
        y_norm: 16000,
        seq: 6,
    };
    feed(&mut v2_host, 0x5542, &pos5.encode());
    feed(&mut v2_host, 0x5542, &stale.encode());
    feed(&mut v2_host, 0x5542, &pos5.encode());
    assert_eq!(v2_host.take_events(), [ControlEvent::CursorPosition(pos5)]);
    // Burst coalesces to the newest position.
    feed(&mut v2_host, 0x5542, &pos6.encode());
    let pos7 = CursorPosition {
        visible: true,
        x_norm: 65535,
        y_norm: 0,
        seq: 7,
    };
    feed(&mut v2_host, 0x5542, &pos7.encode());
    assert_eq!(v2_host.take_events(), [ControlEvent::CursorPosition(pos7)]);

    // Disabling and re-enabling cursor shapes must NOT reset monotonic `cursor_position_seq`:
    // stale in-flight 0x5542 packets from before the toggle stay dropped while newer ones pass.
    v2_host
        .send(ClientMessage::CursorShapeRequest {
            enabled: false,
            want_position: false,
            want_state: false,
        })
        .unwrap();
    v2_host
        .send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: true,
            want_state: false,
        })
        .unwrap();
    host_reads(&mut v2_host);
    feed(&mut v2_host, 0x5542, &pos6.encode());
    feed(&mut v2_host, 0x5542, &pos7.encode());
    assert!(
        v2_host.take_events().is_empty(),
        "stale packets <= 7 stay dropped after re-enable"
    );
    let pos8 = CursorPosition {
        visible: true,
        x_norm: 1234,
        y_norm: 5678,
        seq: 8,
    };
    feed(&mut v2_host, 0x5542, &pos8.encode());
    assert_eq!(v2_host.take_events(), [ControlEvent::CursorPosition(pos8)]);
}

#[test]
fn cursor_state_request_fails_closed_when_host_lacks_cursor_state_capability() {
    use rubylight_protocol::cursor_shape::CursorState;

    // A host with CursorShapeVersion 2 (0x5540 + 0x5542) but without CursorShapeVersion 3
    // (`cursor_state: false`) must reject a `want_state: true` request instead of silently
    // downgrading it to v1 positions and leaving automatic mouse mode stuck in Fallback
    // while `idd-push` strips the cursor from video (#222).
    let mut v2_only = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5540, 0x5542],
            cursor_shape_large: true,
            cursor_state: false,
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    assert_eq!(
        v2_only.send(ClientMessage::CursorShapeRequest {
            enabled: true,
            want_position: true,
            want_state: true,
        }),
        Err(SendError::Unsupported)
    );
    assert!(
        host_reads(&mut v2_only).is_empty(),
        "rejected cursor-state request must not send 0x5540 to strip the host cursor"
    );

    // When the host advertises CursorShapeVersion 3 (`cursor_state: true`), the same
    // request succeeds, asks for state on the wire, and delivers v2 CursorState events.
    let mut v3 = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5540, 0x5542],
            cursor_shape_large: true,
            cursor_state: true,
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    v3.send(ClientMessage::CursorShapeRequest {
        enabled: true,
        want_position: true,
        want_state: true,
    })
    .unwrap();
    let sent = host_reads(&mut v3);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2, 0x5540);
    assert_eq!(
        rubylight_protocol::cursor_shape::CursorShapeRequest::decode(&sent[0].3),
        Some(rubylight_protocol::cursor_shape::CursorShapeRequest {
            enabled: true,
            max_edge: 127,
            want_position: true,
            want_state: true,
        })
    );
    let state = CursorState {
        visible: true,
        composited: false,
        x_norm: 32000,
        y_norm: 16000,
        clip: None,
        seq: 1,
    };
    v3.handle_datagram(Instant::now(), &from_host(1, 0x5542, &state.encode()))
        .unwrap();
    assert_eq!(v3.take_events(), [ControlEvent::CursorState(state)]);
}

/// Motion cover's request goes only to a host that announced it, and its moves are heard from the
/// request on.
#[test]
fn motion_cover_is_asked_of_a_host_that_announced_it_and_heard_after_that() {
    use rubylight_protocol::motion_cover::{Move, Moves, Request, Step};
    let request = |enabled| ClientMessage::MotionCoverRequest(Request { enabled });
    let with = |ids: &[u16]| {
        ControlSession::new(
            HostCapabilities {
                control_messages: ids.to_vec(),
                ..rubylight()
            },
            &KEY,
            SessionOptions::default(),
        )
    };
    let mut older = with(&[0x5543, 0x5549]);
    assert_eq!(older.send(request(true)), Err(SendError::Unsupported));
    assert!(older.poll_transmit().is_none());

    let mut session = with(&[0x5559]);
    let warp = crate::frame_warp::FrameWarp::asking(None, 0, false, true);
    session.set_frame_warp(Some(warp.clone()));
    let turn = Step::Moved(Move([1.0, 0.0, 0.01, 0.0, 1.0, 0.0, 0.0, 0.0]));
    let moves = |frame| {
        Moves {
            frame,
            skip: 0,
            steps: vec![turn; 3],
        }
        .encode()
        .unwrap()
    };
    session
        .handle_datagram(Instant::now(), &from_host(0, 0x5559, &moves(6)))
        .unwrap();
    assert_eq!(warp.status().cover.unwrap().heard, 0, "not asked yet");
    session.send(request(true)).unwrap();
    let sent = host_reads(&mut session);
    assert_eq!((sent[0].2, &sent[0].3[..]), (0x5559, &[1, 1, 1, 0][..]));
    session
        .handle_datagram(Instant::now(), &from_host(1, 0x5559, &moves(6)))
        .unwrap();
    assert_eq!(warp.status().cover.unwrap().heard, 1);
}

#[test]
fn the_running_game_is_heard_only_on_the_stream_that_negotiated_it() {
    let now = Instant::now();
    for offered in [false, true] {
        let mut control_messages = vec![0x5530];
        control_messages.extend(offered.then_some(0x555D));
        let mut s = ControlSession::new(
            HostCapabilities {
                control_messages,
                ..rubylight()
            },
            &KEY,
            SessionOptions::default(),
        );
        s.start(now);
        host_reads(&mut s);
        // Portal 2, half a message, a version of later, and no game.
        let bodies = [
            &[1, 0x6C, 2, 0, 0][..],
            &[1, 0x6C],
            &[2, 1, 0, 0, 0],
            &[1, 0, 0, 0, 0],
        ];
        for (i, body) in bodies.into_iter().enumerate() {
            s.handle_datagram(now, &from_host(i as u32 + 1, 0x555D, body))
                .unwrap();
        }
        let expected = if offered {
            vec![
                ControlEvent::RunningGame(Some(620)),
                ControlEvent::RunningGame(None),
            ]
        } else {
            Vec::new()
        };
        assert_eq!(s.take_events(), expected);
    }
}

#[test]
fn guests_changed_only_on_the_stream_that_negotiated_it() {
    let now = Instant::now();
    for offered in [false, true] {
        let mut s = ControlSession::new(
            HostCapabilities {
                control_messages: if offered {
                    vec![0x5530, 0x555F]
                } else {
                    vec![0x5530]
                },
                ..rubylight()
            },
            &KEY,
            SessionOptions::default(),
        );
        s.start(now);
        host_reads(&mut s);
        for (i, body) in [&[][..], &[2], &[1, 0]].into_iter().enumerate() {
            s.handle_datagram(now, &from_host(i as u32 + 1, 0x555F, body))
                .unwrap();
        }
        let expected = if offered {
            vec![ControlEvent::GuestsChanged]
        } else {
            Vec::new()
        };
        assert_eq!(s.take_events(), expected);
    }
}

#[test]
fn access_ends_only_on_a_negotiated_valid_notice() {
    use rubylight_protocol::access::Notice;
    let now = Instant::now();
    for offered in [false, true] {
        let mut s = ControlSession::new(
            HostCapabilities {
                control_messages: if offered { vec![0x5556] } else { vec![0x5530] },
                ..rubylight()
            },
            &KEY,
            SessionOptions::default(),
        );
        s.start(now);
        host_reads(&mut s);
        for (i, body) in [
            Notice::Ending(301).encode(),
            Notice::Ending(300).encode(),
            Notice::Ended.encode(),
        ]
        .iter()
        .enumerate()
        {
            s.handle_datagram(now, &from_host(i as u32 + 1, 0x5556, body))
                .unwrap();
        }
        let expected = if offered {
            vec![
                ControlEvent::AccessNotice(Notice::Ending(300)),
                ControlEvent::AccessNotice(Notice::Ended),
                ControlEvent::Terminated { error: 0 },
            ]
        } else {
            vec![]
        };
        assert_eq!(s.take_events(), expected);
        assert_eq!(s.terminated(), offered.then_some(0));
    }
}

/// A Mac announces 0x5542 and not 0x5540: its cursor stays in the video.
#[test]
fn a_host_with_positions_alone_is_asked_for_them_and_told_to_stop() {
    use rubylight_protocol::cursor_shape::{CursorPosition, CursorShape};
    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5542],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    let ask = |enabled, want_position, want_state| ClientMessage::CursorShapeRequest {
        enabled,
        want_position,
        want_state,
    };
    for shapes_or_state in [ask(true, false, false), ask(true, true, true)] {
        assert_eq!(s.send(shapes_or_state), Err(SendError::Unsupported));
    }
    s.send(ask(true, true, false)).unwrap();
    let sent = host_reads(&mut s);
    assert_eq!((sent[0].2, &sent[0].3[..]), (0x5540, &[2, 1, 96, 0, 1][..]));
    assert!(!s.cursor_shapes_requested());

    let position = CursorPosition {
        visible: true,
        x_norm: 1000,
        y_norm: 2000,
        seq: 1,
    };
    let now = Instant::now();
    s.handle_datagram(now, &from_host(1, 0x5542, &position.encode()))
        .unwrap();
    s.handle_datagram(
        now,
        &from_host(2, 0x5541, &CursorShape::Default.encode().unwrap()),
    )
    .unwrap();
    assert_eq!(s.take_events(), [ControlEvent::CursorPosition(position)]);

    s.send(ask(false, false, false)).unwrap();
    assert_eq!(host_reads(&mut s)[0].3, [1, 0, 96, 0]);
}
