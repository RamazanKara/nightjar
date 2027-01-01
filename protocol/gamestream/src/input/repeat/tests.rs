//! The queue against a real loopback socket and the host's own [`Receiver`].

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aes_gcm::Aes128Gcm;
use aes_gcm::aead::generic_array::GenericArray;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::aes::Aes128;
use aes_gcm::aes::cipher::BlockEncrypt;
use rubylight_protocol::direct_input::{DatagramRef, KEY_BLOCK, MAX_DATAGRAM_BYTES};
use rubylight_protocol::input_repeat::{INPUT_REPEAT_MESSAGE_TYPE, Receiver};
use rubylight_wire::input::{Input, decode};

use super::*;
use crate::control::driver::direct_input::DirectInputSender;
use crate::control::negotiation::{HostCapabilities, encryption, feature};
use crate::input::{InputPacket, InputQueue};
use crate::input::packets::{mouse_button, touch_event};

struct Pc {
    socket: UdpSocket,
    cipher: Aes128Gcm,
    receiver: Receiver,
    contact_lost: Arc<AtomicBool>,
}

fn caps(control_messages: Vec<u16>) -> HostCapabilities {
    HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: feature::CONTROLLER_TOUCH_EVENTS,
        encryption_enabled: encryption::CONTROL_V2,
        control_messages,
        direct_input: true,
        ..Default::default()
    }
}

/// A queue on a launch key of its own: numbers of the datagrams go on per key.
fn pair(key: u8, caps: &HostCapabilities) -> (InputQueue, Pc) {
    let key = [key; 16];
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let contact_lost = Arc::new(AtomicBool::new(false));
    let sender = DirectInputSender::new(
        key,
        UdpSocket::bind("127.0.0.1:0").unwrap(),
        socket.local_addr().unwrap(),
        contact_lost.clone(),
    );
    let mut queue = InputQueue::new(caps);
    queue.set_unbatched(true);
    queue.drain(Instant::now(), false, &mut Vec::new());
    queue.set_direct_input(Some(Arc::new(sender)));
    let mut block = GenericArray::from(KEY_BLOCK);
    Aes128::new(GenericArray::from_slice(&key)).encrypt_block(&mut block);
    let pc = Pc {
        socket,
        cipher: Aes128Gcm::new(&block),
        receiver: Receiver::default(),
        contact_lost,
    };
    (queue, pc)
}

impl Pc {
    /// The next datagram's number and plaintext. Loopback delivers all, though on macOS not
    /// always before the send returns.
    fn next(&self) -> Option<(u32, Vec<u8>)> {
        self.socket
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        self.read()
    }

    fn nothing_more(&self) -> bool {
        self.socket
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        self.read().is_none()
    }

    fn read(&self) -> Option<(u32, Vec<u8>)> {
        let mut wire = [0; MAX_DATAGRAM_BYTES];
        let len = self.socket.recv(&mut wire).ok()?;
        let datagram = DatagramRef::parse(&wire[..len]).unwrap();
        assert!(datagram.header.is_repeat());
        let mut plain = datagram.ciphertext.to_vec();
        self.cipher
            .decrypt_in_place_detached(
                GenericArray::from_slice(&datagram.header.nonce()),
                &datagram.header.aad(),
                &mut plain,
                GenericArray::from_slice(&datagram.gcm_tag),
            )
            .unwrap();
        Some((datagram.header.seq, plain))
    }

    fn direct(&mut self, (seq, body): (u32, Vec<u8>)) -> Vec<Input> {
        let mut inputs = Vec::new();
        self.receiver
            .datagram(seq, &body, |p| inputs.push(decode(p).unwrap()))
            .unwrap();
        inputs
    }

    fn enet(&mut self, packets: &[InputPacket]) -> Vec<Input> {
        let mut inputs = Vec::new();
        for packet in packets {
            assert!(packet.numbered && packet.delivery == Delivery::Reliable);
            self.receiver
                .message(&packet.data, |p| inputs.push(decode(p).unwrap()))
                .unwrap();
        }
        inputs
    }
}

fn pad(buttons: u32, x: i16) -> Input {
    Input::Controller {
        id: 0,
        active: 1,
        buttons,
        left_trigger: 0,
        right_trigger: 0,
        sticks: [x, 0, 0, 0],
    }
}

fn send_pad(q: &mut InputQueue, buttons: u32, x: i16) {
    q.send_controller(0, 1, buttons, 0, 0, (x, 0), (0, 0))
        .unwrap();
}

/// Lets the datagram with what is new leave: when the first copy is due, or at once while ENet
/// holds the messages back.
fn first_datagram(q: &mut InputQueue, messages_left: bool) {
    let next = q.poll_repeat(Instant::now(), messages_left).unwrap();
    if messages_left {
        q.poll_repeat(next, true).unwrap();
    }
}

#[test]
fn a_press_is_repeated_until_the_host_confirms_it() {
    let (mut q, mut pc) = pair(1, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let t0 = Instant::now();
    let mut out = Vec::new();
    send_pad(&mut q, 0x1000, 0);
    assert!(q.needs_wake());
    q.poll(t0, false, &mut out);
    assert_eq!(out.len(), 1);
    assert!(pc.nothing_more(), "ENet's datagram goes first");
    let first = q.poll_repeat(t0, true).unwrap();
    assert_eq!(first, t0 + Duration::from_millis(2));
    assert!(q.has_work() && !q.needs_wake());
    assert!(
        pc.nothing_more(),
        "and alone: Wi-Fi may hold two together back"
    );
    let again = q.poll_repeat(first, true).unwrap();
    let _lost = pc.next().unwrap();

    // Nothing new: the control thread's timer repeats it, no earlier.
    let early = again - Duration::from_millis(1);
    assert_eq!(q.poll_repeat(early, true), Some(again));
    assert!(pc.nothing_more());
    assert!(q.poll_repeat(again, true).is_some());
    let second = pc.next().unwrap();
    let seq = second.0;
    assert_eq!(pc.direct(second), [pad(0x1000, 0)]);
    assert_eq!(pc.enet(&out), [], "ENet's copy came second");
    q.repeat_confirmed(pc.receiver.confirmed());
    assert_eq!(pc.receiver.confirmed(), seq);
    assert!(!q.has_work());
    assert_eq!(q.poll_repeat(again + Duration::from_secs(1), false), None);
    assert!(pc.nothing_more());
}

/// A button and a trigger pulled with it come as two events a moment apart. Neither gets a
/// datagram right behind it, and the first one's copy does not wait any longer.
#[test]
fn two_presses_together_leave_as_one_packet_each() {
    let (mut q, mut pc) = pair(12, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    let mut out = Vec::new();
    send_pad(&mut q, 0x1000, 0);
    q.poll(t0, false, &mut out);
    assert_eq!(q.poll_repeat(t0, true), Some(t0 + ms(2)));
    send_pad(&mut q, 0x3000, 0);
    q.poll(t0 + ms(1), false, &mut out);
    assert_eq!(q.poll_repeat(t0 + ms(1), true), Some(t0 + ms(2)));
    assert!(pc.nothing_more());
    // A third one at the very moment does not put the copy off, or a drum roll had none.
    send_pad(&mut q, 0x7000, 0);
    q.poll(t0 + ms(2), false, &mut out);
    assert_eq!(q.poll_repeat(t0 + ms(2), true), Some(t0 + ms(4)));
    let datagram = pc.next().unwrap();
    assert_eq!(
        pc.direct(datagram),
        [pad(0x1000, 0), pad(0x3000, 0), pad(0x7000, 0)]
    );
    // It has its second copy as soon as any other.
    assert_eq!(q.poll_repeat(t0 + ms(4), true), Some(t0 + ms(8)));
    let _lost = pc.next().unwrap();
    // Later, with those still unconfirmed, a press leaves alone all the same.
    send_pad(&mut q, 0, 0);
    q.poll(t0 + ms(6), false, &mut out);
    assert_eq!(q.poll_repeat(t0 + ms(6), true), Some(t0 + ms(8)));
    assert!(pc.nothing_more());
    // And so does the next after a confirmation that came between the two copies.
    assert!(q.poll_repeat(t0 + ms(8), true).is_some());
    let datagram = pc.next().unwrap();
    assert_eq!(pc.direct(datagram), [pad(0, 0)]);
    q.repeat_confirmed(pc.receiver.confirmed());
    assert!(!q.has_work());
    send_pad(&mut q, 0x1000, 0);
    q.poll(t0 + ms(60), false, &mut out);
    assert_eq!(q.poll_repeat(t0 + ms(60), true), Some(t0 + ms(62)));
    assert!(pc.nothing_more());
}

/// Without a socket for datagrams ENet carries everything, and no timer runs: one in the past
/// would keep the control thread busy for the whole stream.
#[test]
fn without_a_direct_way_nothing_is_timed() {
    let mut q = InputQueue::new(&caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    q.drain(Instant::now(), false, &mut Vec::new());
    let t0 = Instant::now();
    let mut out = Vec::new();
    send_pad(&mut q, 0x1000, 0);
    q.poll(t0, false, &mut out);
    assert_eq!(out.len(), 1);
    for messages_left in [true, false] {
        for wait in [0, 50] {
            let now = t0 + Duration::from_millis(wait);
            assert_eq!(q.poll_repeat(now, messages_left), None);
        }
    }
}

#[test]
fn a_press_after_a_refused_copy_does_not_wait_as_long_as_that_one() {
    let (mut q, mut pc) = pair(13, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    pc.contact_lost.store(true, Ordering::Relaxed);
    send_pad(&mut q, 0x1000, 0);
    q.poll(t0, false, &mut Vec::new());
    assert_eq!(q.poll_repeat(t0, true), Some(t0 + ms(2)));
    assert_eq!(q.poll_repeat(t0 + ms(2), true), Some(t0 + ms(2) + SILENT));
    pc.contact_lost.store(false, Ordering::Relaxed);
    send_pad(&mut q, 0, 0);
    q.poll(t0 + ms(10), false, &mut Vec::new());
    assert_eq!(q.poll_repeat(t0 + ms(10), true), Some(t0 + ms(12)));
    assert!(q.poll_repeat(t0 + ms(12), true).is_some());
    let datagram = pc.next().unwrap();
    assert_eq!(pc.direct(datagram), [pad(0x1000, 0), pad(0, 0)]);
}

/// ENet's window is full, so the message waits there: only a datagram can bring the press now.
#[test]
fn a_press_enet_holds_back_leaves_in_a_datagram_at_once() {
    let (mut q, mut pc) = pair(11, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let now = Instant::now();
    send_pad(&mut q, 0x1000, 0);
    q.poll(now, false, &mut Vec::new());
    let next = q.poll_repeat(now, false);
    assert_eq!(next, Some(now + Duration::from_millis(4)));
    let datagram = pc.next().unwrap();
    assert_eq!(pc.direct(datagram), [pad(0x1000, 0)]);
}

#[test]
fn an_idle_pad_repeats_its_release_until_confirmed_then_only_refreshes() {
    let (mut q, mut pc) = pair(15, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    send_pad(&mut q, 0, 0);
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out), [pad(0, 0)]);
    for messages_left in [true, false] {
        send_pad(&mut q, 0, 5000);
        assert_eq!(pc.direct(pc.next().unwrap()), [pad(0, 5000)]);
        q.repeat_confirmed(pc.receiver.confirmed());

        // The reliable release is lost or stuck in ENet. Drop the first datagram
        // too. The next USB reports carry it until confirmed, before any timer.
        out.clear();
        send_pad(&mut q, 0, 0);
        let now = Instant::now();
        q.poll(now, false, &mut out);
        assert_eq!(out.len(), 1);
        let copy = q.poll_repeat(now, messages_left).unwrap();
        if messages_left {
            assert_eq!(copy, now + Duration::from_millis(2));
            send_pad(&mut q, 0, 0);
        }
        let _lost = pc.next().unwrap();
        send_pad(&mut q, 0, 0);
        assert_eq!(pc.direct(pc.next().unwrap()), [pad(0, 0)]);
        send_pad(&mut q, 0, 0);
        assert!(pc.direct(pc.next().unwrap()).is_empty());
        q.repeat_confirmed(pc.receiver.confirmed());
        assert_eq!(q.poll_repeat(copy, true), None);
        assert!(pc.enet(&out).is_empty());
    }
    for _ in 0..100 {
        send_pad(&mut q, 0, 0);
    }
    assert!(!q.has_work() && !q.needs_wake());
    assert!(pc.nothing_more());
    // At the refresh deadline, only a new report from the pad can send a packet.
    let now = Instant::now();
    q.transport.repeat.as_mut().unwrap().next_idle[0] = now;
    assert_eq!(q.poll_repeat(now + Duration::from_secs(1), true), None);
    send_pad(&mut q, 0, 0);
    assert_eq!(pc.direct(pc.next().unwrap()), [pad(0, 0)]);
    // No acknowledgement of this optional refresh. It cannot start a retry loop.
    assert!(!q.has_work());
    send_pad(&mut q, 0, 0);
    assert!(!q.has_work());
    send_pad(&mut q, 0, 4000);
    assert_eq!(pc.direct(pc.next().unwrap()), [pad(0, 4000)]);
}

#[test]
fn an_idle_pad_still_carries_lost_mouse_motion_before_the_timer() {
    let (mut q, mut pc) = pair(17, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    send_pad(&mut q, 0, 0);
    q.poll(Instant::now(), false, &mut Vec::new());
    first_datagram(&mut q, false);
    assert_eq!(pc.direct(pc.next().unwrap()), [pad(0, 0)]);
    q.repeat_confirmed(pc.receiver.confirmed());

    let mut recover = |q: &mut InputQueue, expected: &[Input]| {
        let lost = pc.next().unwrap();
        send_pad(q, 0, 0);
        assert_eq!(pc.direct(pc.next().unwrap()), expected);
        assert!(pc.direct(lost).is_empty());
        q.repeat_confirmed(pc.receiver.confirmed());
        assert!(!q.has_work());
    };
    q.send_mouse_move(7, -3).unwrap();
    recover(&mut q, &[Input::Relative { x: 7, y: -3 }]);
    // Continuous mouse activity cannot prevent a due refresh either.
    q.transport.repeat.as_mut().unwrap().next_idle[0] = Instant::now();
    q.send_mouse_position(100, 50, 1920, 1080).unwrap();
    recover(
        &mut q,
        &[
            Input::Absolute {
                x: 100,
                y: 50,
                width: 1919,
                height: 1079,
            },
            pad(0, 0),
        ],
    );
}

#[test]
fn an_optional_idle_refresh_cannot_displace_a_retry_from_a_full_datagram() {
    let (mut q, mut pc) = pair(18, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    send_pad(&mut q, 0, 0);
    q.poll(Instant::now(), false, &mut Vec::new());
    first_datagram(&mut q, false);
    let initial = pc.next().unwrap();
    let pad_bytes = initial.1.len() - 1; // Exclude the log count.
    assert_eq!(pc.direct(initial), [pad(0, 0)]);
    q.repeat_confirmed(pc.receiver.confirmed());

    // Four unconfirmed finger positions per pad. Lose every datagram.
    let mut full = Vec::new();
    for i in 0..32u8 {
        q.send_controller_touch(
            1 + i / 4,
            touch_event::MOVE,
            i / 2 % 2,
            u32::from(i % 2),
            0.3,
            0.4,
            1.0,
        )
        .unwrap();
        full = pc.next().unwrap().1;
    }
    assert!(full.len() + pad_bytes > rubylight_protocol::direct_input::MAX_PAYLOAD_BYTES);
    let warp = crate::frame_warp::FrameWarp::new(Some(0), 64);
    q.set_frame_warp(Some(warp.clone()));
    let before = warp.input_seq();
    q.transport.repeat.as_mut().unwrap().next_idle[0] = Instant::now();
    send_pad(&mut q, 0, 0);
    let (seq, body) = pc.next().unwrap();
    assert_eq!(body, full);
    assert_eq!(warp.input_seq(), before, "the pad did not fit");
    q.repeat_confirmed(seq);
    q.transport.repeat.as_mut().unwrap().next_idle[0] = Instant::now();
    send_pad(&mut q, 0, 0);
    assert_eq!(warp.input_seq(), before + 1, "the pad was sent");
}

#[test]
fn an_idle_pad_still_reports_on_reconnect_and_rearrival() {
    let (mut q, mut pc) = pair(16, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    send_pad(&mut q, 0, 0);
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out), [pad(0, 0)]);
    out.clear();
    pc.contact_lost.store(true, Ordering::Relaxed);
    send_pad(&mut q, 0, 0);
    q.poll(Instant::now(), true, &mut out);
    assert!(out.is_empty());
    pc.contact_lost.store(false, Ordering::Relaxed);
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out), [pad(0, 0)]);

    out.clear();
    q.send_controller_arrival(0, 1, 1, 0, 0).unwrap();
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out).last(), Some(&pad(0, 0)));
    out.clear();
    q.transport.direct_input.as_ref().unwrap().clear();
    send_pad(&mut q, 0, 0);
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out), [pad(0, 0)]);
}

#[test]
fn a_moving_stick_carries_the_lost_press_and_wakes_the_control_thread_rarely() {
    let (mut q, mut pc) = pair(2, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    send_pad(&mut q, 0, 0);
    send_pad(&mut q, 0x1000, 0);
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(out.len(), 2);
    q.poll_repeat(Instant::now(), false);
    let _lost = pc.next().unwrap();
    // The stick moves: straight to the wire, with the press in front.
    send_pad(&mut q, 0x1000, 5000);
    assert!(q.is_empty());
    let moved = pc.next().unwrap();
    assert_eq!(
        pc.direct(moved),
        [pad(0, 0), pad(0x1000, 0), pad(0x1000, 5000)]
    );
    q.repeat_confirmed(pc.receiver.confirmed());
    assert!(!q.has_work());
    // The first report after a pause wakes the control thread to watch over it. Later ones
    // before its timer don't.
    send_pad(&mut q, 0x1000, 6000);
    assert!(q.needs_wake());
    q.poll_repeat(Instant::now(), false).unwrap();
    send_pad(&mut q, 0x1000, 7000);
    assert!(!q.needs_wake());
    // Released to the middle: that must arrive, so it is an event.
    out.clear();
    send_pad(&mut q, 0x1000, 0);
    assert!(q.needs_wake());
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out), [pad(0x1000, 0)]);
    // The reports still on their way are from before it.
    for _ in 0..2 {
        let late = pc.next().unwrap();
        assert_eq!(pc.direct(late), []);
    }
}

#[test]
fn a_trigger_pull_is_an_event_and_never_merges_with_its_release() {
    let (mut q, mut pc) = pair(7, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    let pull = |q: &mut InputQueue, trigger: u8| {
        q.send_controller(0, 1, 0, 0, trigger, (0, 0), (0, 0))
            .unwrap();
    };
    pull(&mut q, 0);
    q.poll(Instant::now(), false, &mut out);
    // Not far enough for a shot: a state.
    pull(&mut q, 40);
    assert!(q.is_empty());
    let _lost = pc.next().unwrap();
    pull(&mut q, 200);
    pull(&mut q, 250);
    pull(&mut q, 30);
    pull(&mut q, 0);
    q.poll(Instant::now(), false, &mut out);
    let triggers: Vec<u8> = pc
        .enet(&out)
        .iter()
        .map(|input| match input {
            Input::Controller { right_trigger, .. } => *right_trigger,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(triggers, [0, 250, 0]);
}

/// A throttle held near half pull jitters by a step or two. It is one pull, not many events.
#[test]
fn a_trigger_held_halfway_is_not_pulled_again_and_again() {
    let (mut q, mut pc) = pair(9, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    for n in 0..20 {
        q.send_controller(0, 1, 0, 127 + n % 2, 0, (0, 0), (0, 0))
            .unwrap();
        q.poll(Instant::now(), false, &mut out);
    }
    // The first report of the controller, the pull, and nothing for the 18 after them.
    assert_eq!(pc.enet(&out).len(), 2);
    q.send_controller(0, 1, 0, 95, 0, (0, 0), (0, 0)).unwrap();
    assert!(!q.is_empty(), "let go: an event");
}

/// Fingers and gyro readings that had to wait behind an event travel on its channel. The host
/// must not take them for news after a datagram already brought what followed.
#[test]
fn nothing_on_a_numbered_channel_arrives_after_what_followed_it() {
    for messages_left in [true, false] {
        let (mut q, mut pc) = pair(10, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
        let mut out = Vec::new();
        for (event, x) in [
            (touch_event::DOWN, 0.1),
            (touch_event::MOVE, 0.2),
            (touch_event::UP, 0.3),
        ] {
            q.send_controller_touch(0, event, 0, 0, x, 0.1, 1.0)
                .unwrap();
        }
        q.poll(Instant::now(), false, &mut out);
        first_datagram(&mut q, messages_left);
        let datagram = pc.next().unwrap();
        let events: Vec<u8> = pc
            .direct(datagram)
            .iter()
            .map(|input| match input {
                Input::ControllerTouch { event, .. } => *event,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            events,
            [touch_event::DOWN, touch_event::MOVE, touch_event::UP]
        );
        assert_eq!(out.len(), 3);
        assert_eq!(pc.enet(&out), [], "ENet's copies come second");
    }
}

#[test]
fn a_new_report_after_a_confirmation_is_watched_again() {
    for messages_left in [true, false] {
        let (mut q, mut pc) = pair(8, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
        send_pad(&mut q, 0, 0);
        q.poll(Instant::now(), false, &mut Vec::new());
        first_datagram(&mut q, messages_left);
        let datagram = pc.next().unwrap();
        pc.direct(datagram);
        // Confirmed before the armed repeat fell due: the control thread forgets about it.
        q.repeat_confirmed(pc.receiver.confirmed());
        assert!(!q.has_work());
        send_pad(&mut q, 0, 5000);
        assert!(q.needs_wake());
    }
}

#[test]
fn a_click_takes_the_unconfirmed_pointer_along() {
    let (mut q, mut pc) = pair(3, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    q.send_mouse_position(100, 50, 1920, 1080).unwrap();
    let _lost = pc.next().unwrap();
    q.send_mouse_button(mouse_button::LEFT, true).unwrap();
    q.poll(Instant::now(), false, &mut out);
    let position = Input::Absolute {
        x: 100,
        y: 50,
        width: 1919,
        height: 1079,
    };
    let press = Input::MouseButton {
        button: mouse_button::LEFT,
        down: true,
    };
    assert_eq!(pc.enet(&out), [position.clone(), press]);

    // Relative motion right after a placed pointer waits for it; the click then has both.
    out.clear();
    q.send_mouse_position(100, 50, 1920, 1080).unwrap();
    let _lost = pc.next().unwrap();
    q.send_mouse_move(7, 3).unwrap();
    q.send_mouse_move(1, 1).unwrap();
    q.send_mouse_button(mouse_button::LEFT, false).unwrap();
    q.poll(Instant::now(), false, &mut out);
    let release = Input::MouseButton {
        button: mouse_button::LEFT,
        down: false,
    };
    let inputs = pc.enet(&out);
    assert_eq!(inputs.first(), Some(&position));
    assert_eq!(inputs.last(), Some(&release));
    assert_eq!(
        inputs[1..inputs.len() - 1],
        [Input::Relative { x: 8, y: 4 }]
    );
}

/// Moves made while no datagram could leave wait in the queue, each where it was made.
#[test]
fn a_drag_keeps_its_order_in_numbers() {
    let (mut q, mut pc) = pair(14, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    pc.contact_lost.store(true, Ordering::Relaxed);
    q.send_mouse_move(20, 0).unwrap();
    q.send_mouse_button(mouse_button::LEFT, true).unwrap();
    q.send_mouse_move(-20, 0).unwrap();
    q.send_mouse_button(mouse_button::LEFT, false).unwrap();
    pc.contact_lost.store(false, Ordering::Relaxed);
    q.poll(Instant::now(), false, &mut out);
    let left = |down| Input::MouseButton {
        button: mouse_button::LEFT,
        down,
    };
    let moved = |x| Input::Relative { x, y: 0 };
    let expected = [moved(20), left(true), moved(-20), left(false)];
    assert_eq!(pc.enet(&out), expected, "with every datagram lost");
}

#[test]
fn a_silent_host_gets_no_datagram_and_later_everything() {
    for messages_left in [true, false] {
        let (mut q, mut pc) = pair(4, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
        let t0 = Instant::now();
        let mut out = Vec::new();
        pc.contact_lost.store(true, Ordering::Relaxed);
        q.send_keyboard(0x41, true, 0, 0).unwrap();
        q.poll(t0, false, &mut out);
        let mut tried = t0;
        let mut next = q.poll_repeat(t0, messages_left).unwrap();
        if messages_left {
            tried = next;
            next = q.poll_repeat(tried, true).unwrap();
        }
        assert_eq!(next, tried + SILENT, "no busy loop");
        assert!(pc.nothing_more());
        // A stick report finds no direct way either and stays in the queue.
        q.send_mouse_move(5, 5).unwrap();
        assert!(!q.is_empty());
        pc.contact_lost.store(false, Ordering::Relaxed);
        q.poll(t0, false, &mut out);
        let _ = q.poll_repeat(t0 + SILENT, messages_left);
        let mut inputs = Vec::new();
        while !pc.nothing_more() {}
        q.poll_repeat(t0 + 4 * SILENT, messages_left);
        let last = pc.next().unwrap();
        inputs.extend(pc.direct(last));
        assert_eq!(inputs.len(), 2, "{inputs:?}");
        assert!(matches!(
            inputs[0],
            Input::Keyboard {
                key: 0x41,
                down: true,
                ..
            }
        ));
        assert_eq!(inputs[1], Input::Relative { x: 5, y: 5 });
    }
}

#[test]
fn a_controller_that_left_does_not_come_back_with_a_repeat() {
    for messages_left in [true, false] {
        let (mut q, mut pc) = pair(5, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
        let mut out = Vec::new();
        q.send_controller(1, 3, 0, 0, 0, (0, 0), (0, 0)).unwrap();
        q.poll(Instant::now(), false, &mut out);
        q.send_controller(1, 3, 0, 0, 0, (900, 0), (0, 0)).unwrap();
        let _lost = pc.next().unwrap();
        q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
        q.poll(Instant::now(), false, &mut out);
        first_datagram(&mut q, messages_left);
        let datagram = pc.next().unwrap();
        let inputs = pc.direct(datagram);
        assert!(
            matches!(
                inputs.as_slice(),
                [
                    Input::Controller {
                        id: 1,
                        active: 3,
                        sticks: [0, 0, 0, 0],
                        ..
                    },
                    Input::Controller {
                        id: 0,
                        active: 1,
                        ..
                    }
                ]
            ),
            "{inputs:?}"
        );
    }
}

/// A host that takes every mask at its word must not lose a controller that joins while another
/// one's stick moves, whatever of the packets from before is lost, repeated or late.
#[test]
fn no_packet_leaves_out_a_controller_that_has_joined() {
    // Whom the packets leave plugged in, as such a host reads them.
    fn plugged(inputs: &[Input], mut pads: u16) -> u16 {
        for input in inputs {
            match input {
                Input::Arrival { id, .. } => pads |= 1 << id,
                Input::Controller { active, .. } => pads &= active,
                _ => {}
            }
        }
        pads
    }
    let joined = || {
        let (mut q, pc) = pair(21, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
        let mut before = Vec::new();
        q.send_controller_arrival(0, 1, 1, 0, 0).unwrap();
        q.poll(Instant::now(), false, &mut before);
        // A press and a moving stick the host has not confirmed.
        send_pad(&mut q, 0x1000, 900);
        q.poll(Instant::now(), false, &mut before);
        send_pad(&mut q, 0x1000, 1200);
        let datagram = pc.next().unwrap();
        let mut after = Vec::new();
        q.send_controller_arrival(1, 3, 2, 0, 0).unwrap();
        q.poll(Instant::now(), false, &mut after);
        (q, pc, before, datagram, after)
    };

    // The older datagram comes after the arrival.
    let (_q, mut pc, before, late, after) = joined();
    pc.enet(&before);
    let pads = plugged(&pc.enet(&after), 0b01);
    assert_eq!(pads, 0b11);
    let inputs = pc.direct(late);
    assert_eq!(plugged(&inputs, pads), 0b11, "{inputs:?}");

    // The press is lost, so its channel waits; only the second controller's packets arrive.
    let (mut q, mut pc, before, _lost, after) = joined();
    pc.enet(&before[..1]);
    let second: Vec<_> = after
        .iter()
        .filter(|packet| packet.channel == channel::GAMEPAD_BASE + 1)
        .cloned()
        .collect();
    let pads = plugged(&pc.enet(&second), 0b01);
    assert_eq!(pads, 0b11);
    first_datagram(&mut q, true);
    let datagram = pc.next().unwrap();
    let inputs = pc.direct(datagram);
    assert_eq!(plugged(&inputs, pads), 0b11, "{inputs:?}");
    // The stick is still where the player holds it.
    assert!(matches!(
        inputs.last(),
        Some(Input::Controller {
            id: 0,
            active: 3,
            buttons: 0x1000,
            sticks: [1200, ..],
            ..
        })
    ));

    // It leaves with the next datagram although its message is lost.
    let mut lost = Vec::new();
    q.send_controller(1, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
    q.poll(Instant::now(), false, &mut lost);
    first_datagram(&mut q, true);
    let datagram = pc.next().unwrap();
    assert_eq!(plugged(&pc.direct(datagram), pads), 0b01);
}

#[test]
fn a_finger_lifts_after_its_last_move_and_never_moves_again() {
    let (mut q, mut pc) = pair(6, &caps(vec![INPUT_REPEAT_MESSAGE_TYPE]));
    let mut out = Vec::new();
    q.send_controller_touch(0, touch_event::DOWN, 0, 0, 0.1, 0.1, 1.0)
        .unwrap();
    q.poll(Instant::now(), false, &mut out);
    q.send_controller_touch(0, touch_event::MOVE, 0, 0, 0.2, 0.1, 1.0)
        .unwrap();
    let late = pc.next().unwrap();
    q.send_controller_touch(0, touch_event::UP, 0, 0, 0.3, 0.1, 0.0)
        .unwrap();
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(pc.enet(&out).len(), 2);
    assert_eq!(pc.direct(late), [], "a move from before the finger lifted");
}

/// Stock hosts and older Rubylight hosts: nothing changes on the wire.
#[test]
fn a_host_that_does_not_list_the_message_gets_plain_input() {
    for caps in [
        caps(Vec::new()),
        HostCapabilities {
            direct_input: false,
            ..caps(vec![INPUT_REPEAT_MESSAGE_TYPE])
        },
    ] {
        let mut q = InputQueue::new(&caps);
        let mut out = Vec::new();
        q.drain(Instant::now(), false, &mut Vec::new());
        send_pad(&mut q, 0x1000, 0);
        q.send_keyboard(0x41, true, 0, 0).unwrap();
        q.poll(Instant::now(), false, &mut out);
        assert!(out.iter().all(|p| !p.numbered));
        assert_eq!(decode(&out[0].data).unwrap(), pad(0x1000, 0));
        assert_eq!(q.poll_repeat(Instant::now(), false), None);
        assert!(!q.has_work());
    }
}

#[test]
fn touch_pen_and_haptics_keep_their_messages() {
    for channel in [
        channel::GENERIC,
        channel::URGENT,
        channel::PEN,
        channel::TOUCH,
        0x08,
    ] {
        assert!(!is_numbered(channel), "{channel:#x}");
    }
    for channel in [channel::KEYBOARD, channel::MOUSE, 0x10, 0x1F, 0x20, 0x2F] {
        assert!(is_numbered(channel), "{channel:#x}");
        assert!(usize::from(channel) < rubylight_protocol::input_repeat::CHANNELS);
    }
    assert_eq!(
        channel::MOUSE,
        rubylight_protocol::input_repeat::MOUSE_CHANNEL
    );
}
