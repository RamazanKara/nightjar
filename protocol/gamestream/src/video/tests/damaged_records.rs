//! PyroWave frames that lost more packets than parity repairs. The records that arrived are shown
//! either way: these tests are about when, one reorder grace after the frame's last packet and not
//! with the first packet of the next frame.

use super::early_chunks::{Blocks, assert_chunks_make_the_frames, records};
use super::*;

/// When the first packet arrives, and how far apart they come.
const START_US: u64 = 17_000;
const APART_US: u64 = 40;

/// Sends `packets` without those in `lost` and returns when the last one arrived.
fn send(
    rx: &mut VideoReceiver,
    packets: &[Vec<u8>],
    lost: &[usize],
    start_us: u64,
    events: &mut Vec<VideoEvent>,
) -> u64 {
    let mut at = start_us;
    for (index, packet) in packets.iter().enumerate() {
        at = start_us + APART_US * index as u64;
        if !lost.contains(&index) {
            rx.receive(packet, at, events);
        }
    }
    at
}

fn unrecovered(events: &[VideoEvent]) -> usize {
    events
        .iter()
        .filter(|e| {
            matches!(
                e,
                VideoEvent::Signal(VideoSignal::FecBlock(FecBlock {
                    unrecovered: true,
                    ..
                }))
            )
        })
        .count()
}

#[test]
fn a_damaged_frame_does_not_wait_for_the_next_one() {
    for early in [false, true] {
        // Eight data packets with two of parity, and three lost.
        let mut host = Blocks::new();
        let first = host.frame(&[8], 1).concat();
        let second = host.frame(&[8], 2).concat();
        let lost = [2, 3, 5];

        // The frame the next one ends, as every frame that lost its last packet still is.
        let mut old = records(early);
        let mut expected = Vec::new();
        for (index, packet) in first.iter().enumerate() {
            if !lost.contains(&index) {
                old.receive(packet, START_US, &mut expected);
            }
        }
        old.receive(&second[0], START_US, &mut expected);
        old.expire_reorder(START_US + 1_000, &mut expected);

        let mut rx = records(early);
        let mut events = Vec::new();
        let last = send(&mut rx, &first, &lost, START_US, &mut events);
        assert!(frames(&events).is_empty());
        assert_eq!(rx.reorder_deadline_us(), Some(last + 1_000));
        rx.expire_reorder(last + 999, &mut events);
        assert!(frames(&events).is_empty(), "the grace is not over");
        rx.expire_reorder(last + 1_000, &mut events);
        assert_eq!(frames(&events).len(), 1);
        assert_eq!(frames(&events)[0].number, 1);
        assert_eq!(frames(&events)[0].data(), frames(&expected)[0].data());
        assert_eq!(unrecovered(&events), 1);
        assert_eq!(rx.reorder_deadline_us(), None);

        // What was lost comes after all: too late, and nothing is shown twice.
        rx.receive(&first[2], last + 1_100, &mut events);
        assert_eq!(frames(&events).len(), 1);
        assert_eq!(rx.reorder_deadline_us(), None);

        // The next frame is untouched.
        send(&mut rx, &second, &[], START_US + 16_667, &mut events);
        assert_eq!(frames(&events).len(), 2);
        assert_eq!(frames(&events)[1].number, 2);
        assert_eq!(unrecovered(&events), 1);
        assert_eq!(rx.stats().frame_drops, 0);
        if early {
            assert_chunks_make_the_frames(&events);
        }
    }
}

#[test]
fn one_lost_packet_ends_a_frame_without_parity_the_same_way() {
    // Fine detail travels without parity on most streams, so one lost packet is enough. The
    // sequence numbers wrap within the frame.
    for early in [false, true] {
        for lost in [0, 1, 6] {
            let mut host = Blocks::starting_at(u16::MAX - 3);
            let packets = host.frame_with_parity(&[8], 1, 0).concat();
            assert_eq!(packets.len(), 8);
            let mut rx = records(early);
            let mut events = Vec::new();
            let last = send(&mut rx, &packets, &[lost], START_US, &mut events);
            assert_eq!(rx.reorder_deadline_us(), Some(last + 1_000), "lost {lost}");
            rx.expire_reorder(last + 1_000, &mut events);
            assert_eq!(frames(&events).len(), 1, "lost {lost}");
            assert_eq!(unrecovered(&events), 1);
            if early {
                assert_chunks_make_the_frames(&events);
            }
        }
    }
}

#[test]
fn a_datagram_after_the_grace_ends_the_frame_as_the_timer_does() {
    let mut host = Blocks::new();
    let first = host.frame(&[8], 1).concat();
    let second = host.frame(&[8], 2).concat();
    let mut rx = records(false);
    let mut events = Vec::new();
    let last = send(&mut rx, &first, &[2, 3, 5], START_US, &mut events);
    // A packet stamped at the deadline still counts for the frame, one after it does not.
    rx.receive(&first[0], last + 1_000, &mut events);
    assert!(frames(&events).is_empty());
    rx.receive(&second[0], last + 1_001, &mut events);
    assert_eq!(frames(&events).len(), 1);
    // The packet that ended it is the next frame's first, not lost with it.
    for packet in &second[1..8] {
        rx.receive(packet, last + 1_100, &mut events);
    }
    let numbers: Vec<u32> = frames(&events).iter().map(|f| f.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(unrecovered(&events), 1);
}

#[test]
fn an_overtaken_packet_still_completes_the_frame_within_the_grace() {
    let mut host = Blocks::new();
    let packets = host.frame(&[8], 1).concat();
    let mut rx = records(false);
    let mut events = Vec::new();
    let last = send(&mut rx, &packets, &[2, 3, 5], START_US, &mut events);
    // One of three back is enough for the two of parity.
    rx.receive(&packets[3], last + 900, &mut events);
    assert_eq!(frames(&events).len(), 1);
    assert_eq!(rx.stats().packets_recovered, 2);
    assert_eq!(unrecovered(&events), 0);
    assert_eq!(rx.reorder_deadline_us(), None);
    rx.expire_reorder(last + 2_000, &mut events);
    assert_eq!(frames(&events).len(), 1);
}

#[test]
fn a_packet_that_fills_one_of_several_holes_does_not_start_the_grace_again() {
    let mut host = Blocks::new();
    let packets = host.frame(&[8], 1).concat();
    let mut rx = records(false);
    let mut events = Vec::new();
    let last = send(&mut rx, &packets, &[1, 2, 3, 5], START_US, &mut events);
    rx.receive(&packets[3], last + 900, &mut events);
    assert_eq!(rx.reorder_deadline_us(), Some(last + 1_000));
}

#[test]
fn packets_of_the_next_frame_do_not_wait_once_the_damaged_one_is_gone() {
    let mut host = Blocks::new();
    let first = host.frame(&[8], 1).concat();
    let second = host.frame(&[8], 2).concat();
    let mut rx = records(false);
    let mut events = Vec::new();
    let last = send(&mut rx, &first, &[2, 3, 5], START_US, &mut events);
    // The whole next frame comes within the grace and has to wait behind this one.
    for (n, packet) in second.iter().enumerate() {
        rx.receive(packet, last + 500 + n as u64, &mut events);
    }
    assert!(frames(&events).is_empty());
    assert_eq!(rx.reorder_deadline_us(), Some(last + 1_000));
    rx.expire_reorder(last + 1_000, &mut events);
    let numbers: Vec<u32> = frames(&events).iter().map(|f| f.number).collect();
    assert_eq!(numbers, [1, 2]);
}

#[test]
fn only_the_last_block_ends_a_frame() {
    let mut host = Blocks::new();
    let blocks = host.frame(&[8, 8], 1);
    let mut rx = records(false);
    let mut events = Vec::new();
    // The first block is damaged and its last packet is in, but half the frame is still to come.
    let last = send(&mut rx, &blocks[0], &[2, 3, 5], START_US, &mut events);
    assert_eq!(rx.reorder_deadline_us(), None);
    rx.expire_reorder(last + 5_000, &mut events);
    assert!(frames(&events).is_empty());
    // The second one is damaged too.
    let last = send(&mut rx, &blocks[1], &[1, 2, 4], last + 5_040, &mut events);
    rx.expire_reorder(last + 1_000, &mut events);
    assert_eq!(frames(&events).len(), 1);
    assert_eq!(unrecovered(&events), 2);
}

#[test]
fn a_frame_without_its_last_packet_waits_for_the_next_one() {
    let mut host = Blocks::new();
    let first = host.frame(&[8], 1).concat();
    let second = host.frame(&[8], 2).concat();
    let mut rx = records(false);
    let mut events = Vec::new();
    // It may still be on its way, so nothing says that the frame is over.
    let last = send(&mut rx, &first, &[2, 3, 9], START_US, &mut events);
    assert_eq!(rx.reorder_deadline_us(), None);
    rx.expire_reorder(last + 5_000, &mut events);
    assert!(frames(&events).is_empty());
    rx.receive(&second[0], last + 7_000, &mut events);
    rx.expire_reorder(last + 8_000, &mut events);
    assert_eq!(frames(&events).len(), 1);
}
