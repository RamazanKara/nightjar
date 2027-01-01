//! GameStream packet checks for the shared poll.
use super::*;
use crate::input::packets::InputWire;
use crate::control::negotiation::HostCapabilities;
use crate::input::event::mouse_button;

#[test]
fn mouse_button_waits_behind_settling_text() {
    let caps = HostCapabilities {
        app_version: [7, 1, 431, -1],
        ..Default::default()
    };
    let mut queue = InputQueue::new(&caps);
    let t0 = Instant::now();
    let mut out = Vec::new();
    queue.drain(t0, false, &mut out);
    out.clear();

    // Queue text followed immediately by a left click.
    queue.send_text("hi").unwrap();
    queue.send_mouse_button(mouse_button::LEFT, true).unwrap();

    // During TEXT_SETTLE, the click must NOT overtake the text.
    let wake = queue.poll(t0, false, &mut out);
    assert!(out.is_empty(), "click must wait behind settling text");
    assert_eq!(wake, Some(t0 + TEXT_SETTLE));

    // Once TEXT_SETTLE elapses, text emits strictly before the mouse click.
    queue.poll(t0 + TEXT_SETTLE, false, &mut out);
    assert_eq!(out.len(), 3);
    assert_eq!(out[0].data, InputEvent::Text(b"h".to_vec()).encode(true));
    assert_eq!(out[1].data, InputEvent::Text(b"i".to_vec()).encode(true));
    assert_eq!(
        out[2].data,
        InputEvent::MouseButton {
            button: mouse_button::LEFT,
            down: true,
        }
        .encode(true)
    );
}
