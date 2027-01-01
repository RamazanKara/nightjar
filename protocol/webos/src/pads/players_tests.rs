//! Two controllers change places on the TV: the PC sees both let go, then each under its new number.

use nightjar_core::control::HostCapabilities;

use super::*;
use crate::pads::tests::test_pad;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    State { number: u8, mask: u16, buttons: u16 },
    Arrival { number: u8, kind: u8 },
}

impl Sent {
    fn read(data: &[u8]) -> Option<Self> {
        let short = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        let magic = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?);
        match magic {
            0x0000_000C if data.len() >= 18 => Some(Self::State {
                number: data[10],
                mask: short(12),
                buttons: short(16),
            }),
            0x5500_0004 => Some(Self::Arrival {
                number: data[8],
                kind: data[9],
            }),
            _ => None,
        }
    }
}

fn queue(replaces: bool) -> InputQueue {
    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    queue.set_replaces_controllers(replaces);
    queue
}

fn sent(queue: &mut InputQueue) -> Vec<Sent> {
    let mut packets = Vec::new();
    queue.drain(
        Instant::now() + Duration::from_millis(50),
        false,
        &mut packets,
    );
    packets.iter().filter_map(|p| Sent::read(&p.data)).collect()
}

/// Controllers of these SDL types at 0, 1, … with the ids 10, 11, …
fn couch(kinds: &[i32]) -> Pads {
    let mut pads = Pads::default();
    for (index, kind) in (0u8..).zip(kinds) {
        let id = 10 + i32::from(index);
        let mut pad = test_pad(id, index, 0);
        pad.sent_as = index;
        pad.controller.kind = *kind;
        pads.pads.insert(id, pad);
    }
    pads
}

fn numbers(pads: &Pads) -> Vec<(u32, u8)> {
    (pads.player_rows().iter())
        .map(|row| (row.id, row.player))
        .collect()
}

#[test]
fn two_controllers_change_places_in_a_stream() {
    let mut pads = couch(&[pad::TYPE_XBOXONE, pad::TYPE_PS5]);
    let mut queue = queue(true);
    pads.announce_all(&mut queue);
    pads.button(&mut queue, 10, pad::A, true);
    pads.pads.get_mut(&10).unwrap().motors.wanted = (7, 7);
    sent(&mut queue);

    pads.hand_over([1, 0], &mut queue);
    assert_eq!(numbers(&pads), [(11, 0), (10, 1)]);
    let packets = sent(&mut queue);
    let state = |number, buttons| Sent::State {
        number,
        mask: 3,
        buttons,
    };
    let first = packets
        .iter()
        .position(|p| matches!(p, Sent::Arrival { .. }))
        .unwrap();
    assert!(
        packets[..first].contains(&state(0, 0)),
        "let go first: {packets:?}"
    );
    for (number, kind) in [(0, CTYPE_PS), (1, CTYPE_XBOX)] {
        assert!(
            packets.contains(&Sent::Arrival { number, kind }),
            "{packets:?}"
        );
    }
    let stays = |p: &Sent| !matches!(p, Sent::State { mask, .. } if *mask != 3);
    assert!(packets.iter().all(stays), "{packets:?}");
    // What the game wants of player 1's motors is the other controller's now.
    assert_eq!(pads.pads[&11].motors.wanted, (7, 7));
    assert_eq!(pads.pads[&10].motors.wanted, (0, 0));

    pads.button(&mut queue, 11, pad::A, true);
    assert_eq!(sent(&mut queue), [state(0, button::A as u16)]);
}

#[test]
fn a_host_that_ignores_a_second_arrival_sees_the_number_leave_first() {
    let left = |kinds: &[i32]| {
        let (mut pads, mut queue) = (couch(kinds), queue(false));
        pads.announce_all(&mut queue);
        sent(&mut queue);
        pads.hand_over([1, 0], &mut queue);
        (sent(&mut queue).into_iter())
            .filter_map(|p| match p {
                Sent::State { number, mask, .. } if mask & (1 << number) == 0 => Some(number),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(left(&[pad::TYPE_XBOXONE, pad::TYPE_PS5]), [1, 0]);
    assert!(left(&[pad::TYPE_XBOXONE, pad::TYPE_XBOXONE]).is_empty());
}

#[test]
fn a_number_is_kept_for_one_that_comes_back_and_the_order_closes_up_before_a_stream() {
    let mut pads = couch(&[pad::TYPE_XBOXONE, pad::TYPE_PS5, pad::TYPE_XBOXONE]);
    pads.exchange([1, 0]);
    let gone = pads.pads.remove(&11).unwrap();
    assert_eq!(pads.number_for(&gone.who()), Some(0));
    assert!(pads.close_up(true).is_empty());
    assert_eq!(numbers(&pads), [(10, 1), (12, 2)]);
    assert_eq!(pads.close_up(false), [0, 1]);
    assert_eq!(numbers(&pads), [(10, 0), (12, 1)]);
    // It comes back before the stream: first again.
    let mut back = gone;
    back.index = 2;
    pads.pads.insert(11, back);
    pads.close_up(false);
    assert_eq!(numbers(&pads), [(11, 0), (10, 1), (12, 2)]);
}

#[test]
fn one_player_and_off_have_no_list() {
    let mut pads = couch(&[pad::TYPE_XBOXONE, pad::TYPE_PS5]);
    for (controllers, lines) in [
        (Controllers::PlayerEach, 2),
        (Controllers::OnePlayer, 0),
        (Controllers::Off, 0),
    ] {
        pads.controllers = controllers;
        assert_eq!(numbers(&pads).len(), lines);
    }
    assert!(numbers(&couch(&[pad::TYPE_XBOXONE])).is_empty());
}

#[test]
fn game_stream_keeps_both_slots_for_different_physical_types() {
    let mut pads = couch(&[pad::TYPE_XBOXONE, pad::TYPE_PS5]);
    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, 0],
        ..Default::default()
    });
    pads.announce_all(&mut queue);
    sent(&mut queue);
    pads.hand_over([1, 0], &mut queue);
    let packets = sent(&mut queue);
    assert!(!packets.is_empty());
    assert!(
        packets
            .iter()
            .all(|p| matches!(p, Sent::State { mask: 3, .. })),
        "{packets:?}"
    );
}

#[test]
fn replacing_a_model_twice_clears_its_identity_and_requests() {
    let mut pads = couch(&[pad::TYPE_PS5, pad::TYPE_XBOXONE]);
    let mut queue = queue(true);
    queue.set_controller_identity(true);
    pads.pads.get_mut(&10).unwrap().controller.vendor = 0x054c;
    pads.pads.get_mut(&11).unwrap().controller.vendor = 0;
    pads.announce_all(&mut queue);
    sent(&mut queue);
    pads.asked[0].light = Some([7, 9, 3]);
    pads.asked[0].motion = [100, 250];
    pads.hand_over([1, 0], &mut queue);
    let mut packets = Vec::new();
    queue.drain(
        Instant::now() + Duration::from_millis(50),
        false,
        &mut packets,
    );
    let arrives = packets
        .iter()
        .position(|p| matches!(Sent::read(&p.data), Some(Sent::Arrival { number: 0, .. })))
        .unwrap();
    assert!(packets[..arrives].iter().any(|p| {
        rubylight_protocol::controller_identity::ControllerIdentity::decode(&p.data)
            .is_ok_and(|i| (i.controller, i.vendor, i.product) == (0, 0, 0))
    }));
    pads.hand_over([1, 0], &mut queue);
    assert_eq!(pads.asked[0], super::Asked::default());
}
