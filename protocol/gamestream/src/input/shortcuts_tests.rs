//! GameStream packet checks for the shared shortcuts.
use super::InputError;
use super::shortcuts::*;
use std::time::{Duration, Instant};
use crate::input::packets::InputWire;
use crate::input::InputQueue;
use crate::input::InputEvent;
use nightjar_policy::shortcuts::Shortcuts;
use std::collections::HashSet;

#[test]
fn focus_loss_menu_or_disconnect_releases_every_owned_key_and_never_resumes() {
    let saved = Shortcuts::parse(r#"{"data":[{"id":"a","name":"A","steps":[{"keys":["CTRL","ALT","TAB"],"delay_ms":20},{"keys":["V"]}]}]}"#).unwrap();
    let caps = crate::control::HostCapabilities {
        app_version: [7, 1, 0, -1],
        ..Default::default()
    };
    let start = Instant::now();
    for cancel_ms in [1, 45, 65] {
        let mut queue = InputQueue::new(&caps);
        let mut packets = vec![];
        queue.drain(start, false, &mut packets);
        packets.clear();
        let physical = HashSet::from([0xA2]);
        let mut playback = Playback::new(&saved.data[0], start).unwrap();
        let now = start + Duration::from_millis(cancel_ms);
        playback
            .advance(start, false, &physical, &mut queue)
            .unwrap();
        assert_eq!(playback.due_in(start), Duration::from_millis(40));
        if cancel_ms >= 40 {
            playback
                .advance(
                    start + Duration::from_millis(40),
                    false,
                    &physical,
                    &mut queue,
                )
                .unwrap();
        }
        playback.advance(now, false, &physical, &mut queue).unwrap();
        playback.advance(now, true, &physical, &mut queue).unwrap();
        playback
            .advance(
                start + Duration::from_secs(10),
                false,
                &physical,
                &mut queue,
            )
            .unwrap();
        assert!(playback.finished());
        queue.drain(now, false, &mut packets);
        let mut expected = vec![
            (0xA4, true, 6),
            (9, true, 6),
            (9, false, 6),
            (0xA4, false, 2),
        ];
        if cancel_ms >= 60 {
            expected.extend([(0x56, true, 2), (0x56, false, 2)]);
        }
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(key, down, modifiers)| {
                InputEvent::Keyboard {
                    key_code: 0x8000 | key,
                    down,
                    modifiers,
                    flags: 0,
                }
                .encode(true)
            })
            .collect();
        assert_eq!(
            packets.iter().map(|p| p.data.clone()).collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn late_press_holds_for_the_full_duration_and_a_full_queue_retries_every_up() {
    let saved = Shortcuts::parse(r#"{"data":[{"id":"a","name":"A","steps":[{"keys":["X"],"delay_ms":20},{"keys":["CTRL","V"],"hold_ms":50}]}]}"#).unwrap();
    let start = Instant::now();
    let mut play = Playback::new(&saved.data[0], start).unwrap();
    let mut queue = InputQueue::new(&Default::default());
    let keys = HashSet::new();
    for ms in [0, 40, 1000] {
        play.advance(start + Duration::from_millis(ms), false, &keys, &mut queue)
            .unwrap();
    }
    let now = start + Duration::from_millis(1049);
    play.advance(now, false, &keys, &mut queue).unwrap();
    assert_eq!(play.due_in(now), Duration::from_millis(1));
    while queue.send_keyboard(0x8041, false, 0, 0).is_ok() {}
    assert_eq!(
        play.advance(now, true, &keys, &mut queue),
        Err(InputError::QueueFull)
    );
    assert!(!play.finished());
    queue.drain(now, false, &mut vec![]);
    play.advance(now, false, &keys, &mut queue).unwrap();
    assert!(play.finished());
    assert_eq!(queue.len(), 2);
    play.advance(now, false, &keys, &mut queue).unwrap();
    assert_eq!(queue.len(), 2);
}
