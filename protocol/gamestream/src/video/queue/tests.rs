//! Unit tests for the RTP video queue (`RtpQueue`).

use super::*;
use crate::video::MAX_RTP_HEADER_SIZE;
use crate::video::tests::config;

/// More packets than a test block uses, so one word covers it whichever way it wraps.
const BLOCK_PACKETS: u16 = 33;

fn packet(seq: u16) -> Packet {
    Packet {
        buf: vec![0u8; 64].into_boxed_slice(),
        len: 32,
        seq,
        receive_time_us: 0,
        presentation_time_us: 0,
        rtp_timestamp: 0,
        is_parity: false,
    }
}

/// A queue whose block already started at `lowest`.
fn queue_at(lowest: u16) -> RtpQueue {
    let mut queue = RtpQueue::new(&config(0x1000));
    queue.buffer_lowest_seq = lowest;
    queue.buffer_highest_seq = lowest.wrapping_add(BLOCK_PACKETS - 1);
    queue.next_contiguous_seq = lowest;
    queue.received_highest_seq = 0;
    queue.use_fast_queue_path = true;
    queue.seen = [0; 57];
    queue.seen_words = 0;
    queue
}

/// A block past the signed-16 midpoint must not read its first packet as out of order.
#[test]
fn a_block_starting_at_or_above_0x8000_takes_its_first_packet_in_order() {
    for lowest in [0x8000u16, 0x8001, 0xFFFF, 0x0000] {
        let mut queue = queue_at(lowest);
        assert!(
            queue.queue_packet(packet(lowest), false).is_ok(),
            "lowest {lowest:#06x}"
        );
        assert_eq!(queue.next_contiguous_seq, lowest.wrapping_add(1));
    }
}

/// A duplicate after a reordered packet is rejected, inside the contiguous run or behind it.
#[test]
fn a_duplicate_is_rejected_under_reordering() {
    let mut queue = queue_at(0x8000);
    assert!(queue.queue_packet(packet(0x8002), false).is_ok());
    assert!(!queue.use_fast_queue_path);
    assert_eq!(queue.next_contiguous_seq, 0x8000);
    assert!(queue.queue_packet(packet(0x8000), false).is_ok());
    assert_eq!(queue.next_contiguous_seq, 0x8000);
    assert!(queue.queue_packet(packet(0x8000), false).is_err());
    assert!(queue.queue_packet(packet(0x8002), false).is_err());
    assert_eq!(queue.pending.len(), 2);
}

#[test]
fn duplicates_on_both_sides_of_a_gap_are_rejected_across_sequence_wrap() {
    let mut queue = queue_at(0xfffe);
    for seq in [0xfffe, 0xffff, 0, 2, 1] {
        assert!(queue.queue_packet(packet(seq), false).is_ok());
    }
    for seq in [0xfffe, 0xffff, 0, 1, 2] {
        assert!(queue.queue_packet(packet(seq), false).is_err());
    }
    assert_eq!(queue.pending.len(), 5);
}

/// The presentation time is the timestamp's, whether computed for the block's first packet
/// or reused for the rest; a packet with another timestamp gets its own.
#[test]
fn a_blocks_packets_share_one_presentation_time() {
    let mut queue = queue_at(10);
    for (seq, timestamp) in [(10u16, 9000u32), (11, 9000), (12, 18000)] {
        let mut p = packet(seq);
        p.rtp_timestamp = timestamp;
        assert!(queue.queue_packet(p, false).is_ok());
    }
    let times: Vec<u64> = queue
        .pending
        .iter()
        .map(|p| p.presentation_time_us)
        .collect();
    assert_eq!(times, [100_000, 100_000, 200_000]);
}

/// The flag that lets a completed block skip its sort holds only while every packet came
/// in order.
#[test]
fn the_in_order_flag_drops_at_the_first_packet_out_of_order() {
    let mut queue = queue_at(10);
    for seq in [10u16, 11, 12] {
        assert!(queue.queue_packet(packet(seq), false).is_ok());
    }
    assert!(queue.use_fast_queue_path);
    assert!(queue.queue_packet(packet(14), false).is_ok());
    assert!(!queue.use_fast_queue_path);
}

fn av1_block_datagrams(
    frame: u32,
    frame_type: u8,
    block: u8,
    block_count: u8,
    seq_start: u16,
    data_count: usize,
    fec_percent: usize,
) -> Vec<Vec<u8>> {
    let packet_size = 1024usize;
    let slice = packet_size - 16;
    let mut data = vec![1, 0, 0, frame_type];
    data.extend_from_slice(&(slice as u16).to_le_bytes());
    data.extend_from_slice(&[0, 0]);
    data.resize(data_count * slice, 0x41);
    (0..data_count)
        .map(|i| {
            let mut s = vec![0u8; packet_size + 16];
            s[0] = 0x90;
            s[2..4].copy_from_slice(&seq_start.wrapping_add(i as u16).to_be_bytes());
            s[4..8].copy_from_slice(&(frame * 1500).to_be_bytes());
            s[16..20].copy_from_slice(
                &((frame.wrapping_mul(16).wrapping_add(i as u32)) << 8).to_le_bytes(),
            );
            s[20..24].copy_from_slice(&frame.to_le_bytes());
            s[24] = FLAG_CONTAINS_PIC_DATA
                | if i == 0 { FLAG_SOF } else { 0 }
                | if i + 1 == data_count { FLAG_EOF } else { 0 };
            s[26] = 0x10;
            s[27] = (block << 4) | ((block_count - 1) << 6);
            let info = ((i as u32) << 12)
                | ((data_count as u32) << 22)
                | ((fec_percent as u32) << 4);
            s[28..32].copy_from_slice(&info.to_le_bytes());
            s[32..32 + slice].copy_from_slice(&data[i * slice..(i + 1) * slice]);
            s
        })
        .collect()
}

/// A >32,768 RTP sequence gap or >32,768 frame jump after roaming/dropouts must not be
/// filtered by the stale 16-bit sequence window, while duplicates in an active block still are.
#[test]
fn a_seq_gap_past_32768_on_a_new_frame_is_not_rejected() {
    let mut rx = super::super::VideoReceiver::new(config(0x1000));
    let mut events = Vec::new();
    for pkt in av1_block_datagrams(1, 2, 0, 1, 100, 2, 0) {
        rx.receive(&pkt, 1000, &mut events);
    }
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, super::super::VideoEvent::Frame(_)))
            .count(),
        1
    );

    // Next frame (an IDR keyframe after a roam/outage) arrives after a >32,768 packet gap
    // (seq 40_100 is "before" 102 in 16-bit modular arithmetic) and a >32,768 frame jump.
    events.clear();
    let jump_seq = 100u16.wrapping_add(40_000);
    let jump_frame = 40_000u32;
    for pkt in av1_block_datagrams(jump_frame, 2, 0, 1, jump_seq, 2, 0) {
        assert!(!rx.queue.rejects_datagram(&pkt));
        rx.receive(&pkt, 80_000_000, &mut events);
    }
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, super::super::VideoEvent::Frame(_)))
            .count(),
        1
    );

    // An already-contiguous packet in the active in-progress block is still rejected.
    let active = av1_block_datagrams(jump_frame + 1, 1, 0, 1, jump_seq + 10, 3, 0);
    rx.receive(&active[0], 80_001_000, &mut events);
    assert!(rx.queue.rejects_datagram(&active[0]));
}

/// Losing block 0 of frame N+1 after speculative RFI (or completion) on frame N must not emit
/// a fabricated 0%-loss FecStatus and must still notify frame lost for N+1.
#[test]
fn multi_fec_block_0_loss_emits_no_stale_fec_status_and_notifies_frame_lost() {
    use super::super::{FrameType, VideoEvent, VideoReceiver};

    // Case 1: clean completion on frame 1 (pending empty), then block 0 of frame 2 is lost.
    let mut rx = VideoReceiver::new(VideoConfig {
        rfi: true,
        ..config(0x1000)
    });
    let mut events = Vec::new();
    for pkt in av1_block_datagrams(1, 2, 0, 1, 100, 2, 20) {
        rx.receive(&pkt, 1000, &mut events);
    }
    rx.frame_decoded(FrameType::Idr);
    events.clear();

    let frame2_block1 = av1_block_datagrams(2, 1, 1, 2, 110, 2, 20);
    rx.receive(&frame2_block1[0], 2000, &mut events);
    rx.expire_reorder(3000, &mut events);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::FecStatus(_)))),
        "must not emit FecStatus from stale empty pending: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
        )),
        "must notify frame lost for frame 2: {events:?}"
    );

    // Case 2: fresh receiver with a decoded IDR on frame 1, then speculative RFI fires on
    // frame 2 (4 data + 1 parity, 2 data lost), then block 0 of frame 3 is lost and block 1
    // arrives.
    let mut rx = VideoReceiver::new(VideoConfig {
        rfi: true,
        ..config(0x1000)
    });
    events.clear();
    for pkt in av1_block_datagrams(1, 2, 0, 1, 100, 2, 20) {
        rx.receive(&pkt, 1000, &mut events);
    }
    rx.frame_decoded(FrameType::Idr);
    events.clear();
    let frame2 = av1_block_datagrams(2, 1, 0, 1, 110, 4, 20);
    rx.receive(&frame2[0], 3000, &mut events);
    rx.receive(&frame2[3], 3001, &mut events);
    rx.expire_reorder(4001, &mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
    )));
    events.clear();

    let frame3_block1 = av1_block_datagrams(3, 1, 1, 2, 120, 2, 20);
    rx.receive(&frame3_block1[0], 4100, &mut events);
    rx.expire_reorder(5100, &mut events);
    let fec_statuses: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            VideoEvent::Signal(VideoSignal::FecStatus(s)) => Some(*s),
            _ => None,
        })
        .collect();
    assert_eq!(
        fec_statuses.len(),
        1,
        "only frame 2's abandoned block: {fec_statuses:?}"
    );
    assert_eq!(fec_statuses[0].frame_index, 2);
    assert!(
        events.iter().any(|e| matches!(
            e,
            VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 3 })
                | VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 3, last: 3 })
        )),
        "speculative RFI on frame 2 must not suppress frame 3's loss: {events:?}"
    );
}

/// When FEC recovery validates an earlier missing shard but rejects a later missing shard as
/// corrupt, none of the staged recovered shards may be committed to `pending`/`seen`, so genuine
/// late arrivals for those sequences are accepted rather than dropped as duplicates.
#[test]
fn partial_corrupt_fec_recovery_leaves_pending_and_seen_clean_for_late_packets() {
    use super::super::{VideoEvent, VideoReceiver};

    let mut rx = VideoReceiver::new(config(0x1000));
    let mut events = Vec::new();
    // Establish baseline frame 1 so frame 2 is a normal block.
    for pkt in av1_block_datagrams(1, 2, 0, 1, 100, 2, 0) {
        rx.receive(&pkt, 1000, &mut events);
    }
    events.clear();

    let data_count = 4usize;
    let parity_count = 2usize;
    let fec_percent = 50usize; // (4 * 50 + 99) / 100 = 2 parity shards
    let seq_start = 110u16;
    let frame = 2u32;
    let packet_size = 1024usize;
    let receive_size = packet_size + MAX_RTP_HEADER_SIZE;
    let data = av1_block_datagrams(frame, 2, 0, 1, seq_start, data_count, fec_percent);

    // Encode parity from data where shard 2 has an invalid flag bit (0x80) while shard 1 is valid.
    // Recovering shards 1 and 2 from (D0, D3, P4, P5) validates shard 1 then fails shard 2.
    let mut shards = data.clone();
    shards[2][24] |= 0x80;
    shards.extend((0..parity_count).map(|_| vec![0u8; receive_size]));
    let rs = ReedSolomon::new(data_count, parity_count).unwrap();
    {
        let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(Vec::as_mut_slice).collect();
        rs.encode(&mut refs, receive_size).unwrap();
    }
    let mut parity = shards.split_off(data_count);
    for (p_idx, p) in parity.iter_mut().enumerate() {
        p[0] = 0x90;
        p[2..4].copy_from_slice(&seq_start.wrapping_add((data_count + p_idx) as u16).to_be_bytes());
        p[4..8].copy_from_slice(&(frame * 1500).to_be_bytes());
        p[20..24].copy_from_slice(&frame.to_le_bytes());
        p[27] = 0;
        let info = (((data_count + p_idx) as u32) << 12)
            | ((data_count as u32) << 22)
            | ((fec_percent as u32) << 4);
        p[28..32].copy_from_slice(&info.to_le_bytes());
    }

    // Receive D0, D3, P4, P5 -> triggers FEC recovery for missing D1 (valid) and D2 (corrupt).
    rx.receive(&data[0], 2000, &mut events);
    rx.receive(&data[3], 2001, &mut events);
    rx.receive(&parity[0], 2002, &mut events);
    rx.receive(&parity[1], 2003, &mut events);

    assert_eq!(rx.stats().packets_recovered, 0, "failed recovery must not count recovered shards");
    assert_eq!(rx.queue.received_data_packets, 2, "only genuine D0 and D3 should be queued");
    assert!(
        !events.iter().any(|e| matches!(e, VideoEvent::Frame(_))),
        "corrupt FEC recovery must not emit a frame"
    );

    // Now the genuine late D1 and D2 arrive: D1 must NOT be rejected as a duplicate!
    rx.receive(&data[1], 2004, &mut events);
    rx.receive(&data[2], 2005, &mut events);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, VideoEvent::Frame(_)))
            .count(),
        1,
        "genuine late packets must complete the frame cleanly after aborted FEC recovery"
    );
}

#[test]
fn reordered_data_keeps_payloads_across_wrap_and_incomplete_blocks() {
    let lowest = 0xfffc_u16;
    let mut queue = queue_at(lowest);
    queue.buffer_data_packets = 8;
    for offsets in [
        &[0, 1, 3, 5, 6, 7, 2, 4][..],
        &[7, 6, 5, 4, 3, 2, 1, 0],
        &[0, 1, 7, 5, 3],
    ] {
        queue.pending.clear();
        queue.next_contiguous_seq = lowest;
        queue.use_fast_queue_path = true;
        queue.seen.fill(0);
        for &offset in offsets {
            let mut p = packet(lowest.wrapping_add(offset));
            p.buf[0] = offset as u8;
            assert!(queue.queue_packet(p, false).is_ok());
        }
        queue.order_data_packets();
        let mut expected = offsets.to_vec();
        expected.sort_unstable();
        assert_eq!(queue.pending.len(), expected.len());
        for (p, offset) in queue.pending.iter().zip(expected) {
            assert_eq!(p.seq, lowest.wrapping_add(offset));
            assert_eq!(p.buf[0], offset as u8);
        }
    }
}

#[test]
fn malformed_offsets_still_finish_in_sequence_order() {
    for offsets in [[2, 1, 2], [4, 1, 0]] {
        let mut queue = queue_at(0);
        queue.buffer_data_packets = 3;
        queue.pending = offsets.into_iter().map(packet).collect();
        queue.order_data_packets();
        assert!(queue.pending.iter().map(|p| p.seq).is_sorted());
    }
}

#[test]
#[ignore = "release microbenchmark for video block ordering"]
fn benchmark_block_order() {
    use std::hint::black_box;
    use std::time::Instant;

    for count in [32_u16, 200] {
        let mut queue = queue_at(0);
        queue.buffer_data_packets = count.into();
        queue.pending = (0..count).map(packet).collect();
        for case in ["adjacent", "recovered", "interleaved"] {
            let mut arrival: Vec<_> = (0..count).collect();
            let gap = arrival.len() / 4;
            match case {
                "adjacent" => arrival.swap(gap, gap + 1),
                "recovered" => arrival[gap..].rotate_left(1),
                _ => {
                    for pair in arrival[gap..].as_chunks_mut::<2>().0 {
                        pair.swap(0, 1);
                    }
                }
            }
            queue.next_contiguous_seq = gap as u16;
            for direct in [false, true] {
                let start = Instant::now();
                for _ in 0..50_000 {
                    for (p, &seq) in queue.pending.iter_mut().zip(&arrival) {
                        p.seq = seq;
                    }
                    let q = black_box(&mut queue);
                    if direct {
                        q.order_data_packets();
                    } else {
                        let lowest = q.buffer_lowest_seq;
                        q.pending
                            .sort_unstable_by_key(|p| p.seq.wrapping_sub(lowest));
                    }
                    black_box(&q.pending);
                }
                let ns = start.elapsed().as_nanos() / 50_000;
                assert!(queue.pending.iter().map(|p| p.seq).eq(0..count));
                eprintln!("{count} {case} direct={direct} {ns} ns/block including reset");
            }
        }
    }
}
