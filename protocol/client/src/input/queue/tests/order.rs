//! Moves and clicks reach the PC in the order they were made.

use super::*;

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
    assert_eq!(sent[..4], [moved(1), left(true), moved(1), left(false)]);
}
