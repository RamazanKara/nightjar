//! Text, moves and clicks reach the PC in the order they were made, over ENet and beside it.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rubylight_protocol::direct_input::{DatagramRef, FLAG_ADDITIVE};

use super::*;
use crate::control::driver::direct_input::DirectInputSender;

fn left(down: bool) -> Input {
    Input::MouseButton { button: 1, down }
}

fn moved(x: i16) -> Input {
    Input::Relative { x, y: 0 }
}

/// Polls as the driver does, with ENet's window closed or open.
fn take_with_window(q: &mut InputQueue, now: Instant, closed: bool) -> (Vec<Input>, bool) {
    let mut batch = InputBatch::default();
    let (_, waited) = q.poll_batch_with_window(now, false, closed, &mut batch);
    let mut inputs = Vec::new();
    batch.for_each(|_, data, _, _| inputs.push(decode(data).unwrap()));
    (inputs, waited)
}

#[test]
fn overdue_text_leaves_before_a_waiting_click_even_after_a_late_poll() {
    let mut q = queue(&sunshine());
    let t = Instant::now();
    q.send_text("é").unwrap();
    q.send_mouse_button(1, true).unwrap();
    assert!(take(&mut q, t).is_empty());
    assert_eq!(
        take(&mut q, t + 3 * TEXT_SETTLE),
        [Input::Text("é".into()), left(true)]
    );
}

#[test]
fn typing_at_human_speed_only_waits_again_after_a_key_or_focus_change() {
    let mut q = queue(&sunshine());
    let t = Instant::now();
    q.send_text("a").unwrap();
    assert!(take(&mut q, t).is_empty());
    assert_eq!(take(&mut q, t + TEXT_SETTLE), [Input::Text("a".into())]);
    q.send_text("b").unwrap();
    let later = t + Duration::from_millis(100);
    assert_eq!(take(&mut q, later), [Input::Text("b".into())]);

    let check_settle = |q: &mut InputQueue, now| {
        q.send_text("文").unwrap();
        assert_eq!(take(q, now).len(), 1);
        assert!(take(q, now + TEXT_SETTLE / 2).is_empty());
        assert_eq!(take(q, now + TEXT_SETTLE), [Input::Text("文".into())]);
    };
    q.send_keyboard(0x10, false, 0, 0).unwrap();
    check_settle(&mut q, later + Duration::from_millis(100));
    q.send_mouse_button(1, true).unwrap();
    check_settle(&mut q, later + Duration::from_millis(200));
}

#[test]
fn collapsed_pen_button_changes_settle_before_text_but_plain_moves_do_not() {
    let mut q = queue(&sunshine());
    let t = Instant::now();
    q.send_text("a").unwrap();
    assert!(take(&mut q, t).is_empty());
    assert_eq!(take(&mut q, t + TEXT_SETTLE), [Input::Text("a".into())]);

    let move_pen = |q: &mut InputQueue, x| {
        q.send_pen(
            touch_event::MOVE,
            1,
            1,
            x,
            0.5,
            0.5,
            0.,
            0.,
            0,
            0,
            pen::ROLL_UNKNOWN,
        )
        .unwrap();
    };
    move_pen(&mut q, 0.1);
    move_pen(&mut q, 0.2);
    q.send_text("b").unwrap();
    let now = t + 3 * TEXT_SETTLE;
    let mut out = Vec::new();
    assert_eq!(q.poll(now, false, &mut out), Some(now + TEXT_SETTLE));
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].delivery, Delivery::Reliable);
    assert_eq!(take(&mut q, now + TEXT_SETTLE), [Input::Text("b".into())]);

    move_pen(&mut q, 0.3);
    q.send_text("c").unwrap();
    let sent = take(&mut q, now + 2 * TEXT_SETTLE);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1], Input::Text("c".into()));
}

/// A drag made while ENet waits for the PC: press, pull and release each keep their place.
/// Gathered in one move, the way out and the way back would cancel out.
#[test]
fn a_move_after_a_waiting_click_stays_behind_it() {
    for closed in [false, true] {
        let mut q = queue(&sunshine());
        let t0 = Instant::now();
        q.send_mouse_move(15, 0).unwrap();
        q.send_mouse_move(5, 0).unwrap();
        q.send_mouse_button(1, true).unwrap();
        q.send_mouse_move(-5, 0).unwrap();
        q.send_mouse_move(-15, 0).unwrap();
        q.send_mouse_button(1, false).unwrap();
        if closed {
            assert_eq!(take_with_window(&mut q, t0, true), (vec![], true));
        }
        assert_eq!(
            take_with_window(&mut q, t0, false).0,
            [moved(20), left(true), moved(-20), left(false)]
        );
        assert!(q.is_empty());
    }
}

/// Clicks with moves between them for as long as the PC says nothing: the moves share a part of
/// the queue, so no click is refused and no motion lost.
#[test]
fn moves_between_clicks_do_not_fill_the_queue() {
    let mut q = queue(&sunshine());
    for i in 0..100 {
        q.send_mouse_move(1, 0).unwrap();
        q.send_mouse_button(1, i % 2 == 0).unwrap();
    }
    let sent = take(&mut q, Instant::now());
    let clicks = sent
        .iter()
        .filter(|i| matches!(i, Input::MouseButton { .. }));
    assert_eq!(clicks.count(), 100);
    let motion: i32 = sent
        .iter()
        .map(|input| match input {
            Input::Relative { x, .. } => i32::from(*x),
            _ => 0,
        })
        .sum();
    assert_eq!(motion, 100);
    for (i, pair) in sent.chunks(2).enumerate() {
        assert_eq!(pair, [moved(1), left(i % 2 == 0)], "click {i}");
    }
}

/// A host that takes moves as datagrams but no numbers. ENet's batch leaves after the poll, so a
/// datagram from the same poll would come before the click it follows.
#[test]
fn a_datagram_does_not_overtake_the_click_in_the_batch() {
    let pc = UdpSocket::bind("127.0.0.1:0").unwrap();
    let sender = DirectInputSender::new(
        [0x71; 16],
        UdpSocket::bind("127.0.0.1:0").unwrap(),
        pc.local_addr().unwrap(),
        Arc::new(AtomicBool::new(false)),
    );
    // The flags of the next datagram; loopback on macOS takes a moment to deliver one.
    let datagram = |wait: u64| {
        let mut wire = [0; 256];
        pc.set_read_timeout(Some(Duration::from_millis(wait)))
            .unwrap();
        let len = pc.recv(&mut wire).ok()?;
        Some(DatagramRef::parse(&wire[..len]).unwrap().header.flags)
    };
    let mut q = queue(&sunshine());
    q.set_unbatched(true);
    q.set_direct_input(Some(Arc::new(sender)));
    let at = Input::Absolute {
        x: 100,
        y: 50,
        width: 1919,
        height: 1079,
    };

    q.send_mouse_button(1, true).unwrap();
    q.send_mouse_move(20, 0).unwrap();
    assert_eq!(take(&mut q, Instant::now()), [left(true), moved(20)]);
    q.send_mouse_button(1, false).unwrap();
    q.send_mouse_position(100, 50, 1920, 1080).unwrap();
    assert_eq!(take(&mut q, Instant::now()), [left(false), at.clone()]);
    assert_eq!(datagram(20), None);

    // The position goes both ways, and its copy in the batch would undo a move sent beside it.
    q.entries
        .push_back(Entry::AbsoluteMouse((100, 50, 1920, 1080)), Instant::now());
    q.send_mouse_move(7, 0).unwrap();
    assert_eq!(take(&mut q, Instant::now()), [at, moved(7)]);
    assert_eq!(datagram(500), Some(0));
    assert_eq!(datagram(20), None);

    // Alone again, a move takes the short way.
    q.send_mouse_move(3, 0).unwrap();
    assert!(q.is_empty());
    assert_eq!(datagram(500), Some(FLAG_ADDITIVE));
}
