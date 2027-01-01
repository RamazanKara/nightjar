//! GameStream packet checks for the shared hold.
use super::*;
use crate::input::event::modifier;
use crate::input::packets::InputWire;
use crate::control::negotiation::HostCapabilities;
use crate::input::InputQueue;

#[test]
fn extended_and_standard_keys_do_not_collide_in_held_table() {
    let caps = HostCapabilities {
        app_version: [7, 1, 431, -1],
        ..Default::default()
    };
    let mut queue = InputQueue::new(&caps);
    let now = Instant::now();
    let mut out = Vec::new();
    queue.drain(now, false, &mut out);
    out.clear();

    // Main Enter (VK_RETURN = 0x0D, non-extended) pressed down, then keypad Enter
    // (same low byte 0x0D, modifier::EXTENDED) released during host silence.
    queue.hold_key(InputEvent::Keyboard {
            key_code: 0x800D,
            down: true,
            modifiers: 0,
            flags: 0,
    });
    queue.hold_key(InputEvent::Keyboard {
            key_code: 0x800D,
            down: false,
            modifiers: modifier::EXTENDED,
            flags: 0,
    });

    assert!(queue.held_key(0x0D));
    assert!(queue.held_key(0x0D + 256));

    queue.poll(now, false, &mut out);
    assert_eq!(out.len(), 2, "both main and keypad Enter must replay");
    // Release replays before press.
    assert_eq!(
        out[0].data,
        InputEvent::Keyboard {
            key_code: 0x800D,
            down: false,
            modifiers: modifier::EXTENDED,
            flags: 0,
        }
        .encode(true)
    );
    assert_eq!(
        out[1].data,
        InputEvent::Keyboard {
            key_code: 0x800D,
            down: true,
            modifiers: 0,
            flags: 0,
        }
        .encode(true)
    );
}
