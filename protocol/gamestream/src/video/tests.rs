use super::*;
use crate::fec::ReedSolomon;

const PACKET_SIZE: usize = 1024;

/// A single-block host packetizer: 8-byte frame header, then the payload in
/// `PACKET_SIZE - 16` byte shards, with parity over the whole RTP packets.
pub(crate) struct Host {
    seq: u16,
    spi: u32,
    frame: u32,
    fec_percent: usize,
    packet_size: usize,
}

impl Host {
    pub(crate) fn new() -> Self {
        Self::with_packet_size(1024)
    }

    /// A host packetizer for a stream whose `StreamConfig.packetSize` is `packet_size`.
    pub(crate) fn with_packet_size(packet_size: usize) -> Self {
        Self {
            seq: 100,
            spi: 0,
            frame: 1,
            fec_percent: 20,
            packet_size,
        }
    }

    pub(crate) fn frame(&mut self, payload: &[u8], kind: u8) -> Vec<Vec<u8>> {
        let slice = self.packet_size - 16;
        let mut data = vec![1, 0, 0, kind];
        let total = payload.len() + 8;
        let last = if total.is_multiple_of(slice) {
            slice
        } else {
            total % slice
        };
        data.extend_from_slice(&(last as u16).to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(payload);
        let count = total.div_ceil(slice);
        let parity = (count * self.fec_percent).div_ceil(100);
        let mut shards: Vec<Vec<u8>> = (0..count + parity)
            .map(|i| {
                let mut s = vec![0u8; self.packet_size + 16];
                if i < count {
                    s[16..20].copy_from_slice(&((self.spi + i as u32) << 8).to_le_bytes());
                    s[24] = 1 | if i == 0 { 4 } else { 0 } | if i == count - 1 { 2 } else { 0 };
                    s[26] = 0x10;
                    let chunk =
                        &data[(i * slice).min(data.len())..((i + 1) * slice).min(data.len())];
                    s[32..32 + chunk.len()].copy_from_slice(chunk);
                }
                s
            })
            .collect();
        if parity > 0 {
            let rs = ReedSolomon::new(count, parity).unwrap();
            let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
            rs.encode(&mut refs, self.packet_size + 16).unwrap();
        }
        // Like the host: RTP and FEC fields are written after parity.
        for (i, s) in shards.iter_mut().enumerate() {
            s[0] = 0x90;
            s[2..4].copy_from_slice(&self.seq.wrapping_add(i as u16).to_be_bytes());
            s[4..8].copy_from_slice(&self.frame.wrapping_mul(1500).to_be_bytes());
            s[20..24].copy_from_slice(&self.frame.to_le_bytes());
            let info =
                ((i as u32) << 12) | ((count as u32) << 22) | ((self.fec_percent as u32) << 4);
            s[28..32].copy_from_slice(&info.to_le_bytes());
        }
        self.seq = self.seq.wrapping_add((count + parity) as u16);
        self.spi += count as u32;
        self.frame = self.frame.wrapping_add(1);
        shards
    }
}

pub(crate) fn config(format: u32) -> VideoConfig {
    VideoConfig {
        format,
        packet_size: PACKET_SIZE,
        app_version: [7, 1, 431, -1],
        rfi: false,
        pyrowave_records: false,
        early_chunks: false,
        colorspace: COLORSPACE_REC_709,
        encryption_key: None,
        capture_timing: false,
    }
}

pub(crate) fn h264_idr() -> Vec<u8> {
    let mut f = vec![
        0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80,
    ];
    f.extend_from_slice(&[0, 0, 0, 1, 0x65]);
    f.extend((0..3000u32).map(|i| (i % 251) as u8 | 1));
    f
}

pub(crate) fn h264_p(len: usize) -> Vec<u8> {
    let mut f = vec![0, 0, 0, 1, 0x41];
    f.extend((0..len as u32).map(|i| (i % 249) as u8 | 1));
    f
}

fn frames(events: &[VideoEvent]) -> Vec<&Frame> {
    events
        .iter()
        .filter_map(|e| match e {
            VideoEvent::Frame(f) => Some(f),
            _ => None,
        })
        .collect()
}

#[test]
fn h264_frames_in_order() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let mut events = Vec::new();
    let idr = h264_idr();
    let p = h264_p(5000);
    for packet in host.frame(&idr, 2).into_iter().chain(host.frame(&p, 1)) {
        rx.receive(&packet, 1_000_000, &mut events);
    }
    let frames = frames(&events);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].frame_type, FrameType::Idr);
    let kinds: Vec<_> = frames[0].buffers().iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds[..3],
        [BufferType::Sps, BufferType::Pps, BufferType::PicData]
    );
    assert!(kinds[3..].iter().all(|&k| k == BufferType::PicData));
    assert_eq!(&frames[0].data()[..idr.len()], &idr[..]);
    assert_eq!(frames[1].frame_type, FrameType::P);
    // H.264 keeps the zero padding of the last shard.
    assert_eq!(&frames[1].data()[..p.len()], &p[..]);
    assert!(frames[1].data()[p.len()..].iter().all(|&b| b == 0));
}

#[test]
fn only_large_frames_count_for_the_speed_of_the_way() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let mut events = Vec::new();
    let mut now_us = 1_000_000;
    let mut arrived_us = 0;
    for (payload, kind) in [(h264_idr(), 2), (h264_p(5_000), 1), (h264_p(60_000), 1)] {
        let first_us = now_us;
        for packet in host.frame(&payload, kind) {
            rx.receive(&packet, now_us, &mut events);
            now_us += 100;
        }
        arrived_us = now_us - first_us;
    }
    let frames = frames(&events);
    let stats = rx.stats();
    assert_eq!(stats.large_frame_bytes, frames[2].data().len() as u64);
    // From its first packet to the one that completed it.
    assert!(
        stats.large_frame_us > 0 && stats.large_frame_us < arrived_us,
        "{} of {arrived_us}",
        stats.large_frame_us
    );
}

#[test]
fn repaired_interior_shards_use_the_tunnels_wire_size() {
    let payload: Vec<u8> = (0..18_000u32).map(|i| (i * 7) as u8).collect();
    for (wire, announced) in [(1280, 1360), (1264, 1360), (1312, 1392), (1392, 1392)] {
        let mut host = Host::with_packet_size(wire);
        let mut packets = host.frame(&payload, 2);
        let data = (payload.len() + 8).div_ceil(wire - 16);
        // A host can omit the final shard's zero padding. Parity is still full width.
        packets[data - 1].truncate(32 + (payload.len() + 8) % (wire - 16));
        packets.remove(3);
        let mut rx = VideoReceiver::new(VideoConfig {
            packet_size: announced,
            ..config(0x1000)
        });
        let mut events = Vec::new();
        for packet in packets {
            rx.receive(&packet, 5, &mut events);
        }
        assert_eq!(rx.stats().packets_recovered, 1);
        assert_eq!(frames(&events).len(), 1);
        assert_eq!(frames(&events)[0].data(), payload, "{wire} vs {announced}");
    }
}

#[test]
fn a_truncated_parity_packet_cannot_silently_shorten_a_repair() {
    let packets = Host::new().frame(&[7; 5000], 2);
    let mut rx = VideoReceiver::new(config(0x1000));
    let mut events = Vec::new();
    for i in [0, 1, 3, 4] {
        rx.receive(&packets[i], 1, &mut events);
    }
    rx.receive(&packets[5][..512], 2, &mut events);
    assert_eq!(rx.stats().packets_recovered, 0);
    assert!(frames(&events).is_empty());
    rx.receive(&packets[2], 3, &mut events);
    assert_eq!(frames(&events)[0].data(), &[7; 5000]);
}

#[test]
fn a_short_tail_cannot_vouch_for_truncated_parity_when_the_first_shard_is_missing() {
    let payload = [7; 1290];
    let mut host = Host::with_packet_size(1280);
    let packets = host.frame(&payload, 2);
    let mut rx = VideoReceiver::new(VideoConfig {
        packet_size: 1360,
        ..config(0x1000)
    });
    let mut events = Vec::new();
    // Two data shards. The final shard has 34 payload bytes after its headers.
    rx.receive(&packets[1][..66], 1, &mut events);
    rx.receive(&packets[2][..512], 2, &mut events);
    assert_eq!(rx.stats().packets_recovered, 0);
    assert!(frames(&events).is_empty());
    assert!(fec_blocks(&events).is_empty());
    // A genuine first shard can still complete the frame.
    rx.receive(&packets[0], 3, &mut events);
    assert_eq!(frames(&events)[0].data(), payload);
}

#[test]
fn a_failed_width_check_reports_loss_if_the_missing_shard_never_arrives() {
    let mut host = Host::with_packet_size(1280);
    let mut rx = VideoReceiver::new(VideoConfig {
        rfi: true,
        packet_size: 1360,
        ..config(0x1000)
    });
    for packet in host.frame(&[42; 12], 2) {
        rx.receive(&packet, 0, &mut Vec::new());
    }
    rx.frame_decoded(FrameType::Idr);
    let packets = host.frame(&[7; 1290], 1);
    let mut events = Vec::new();
    rx.receive(&packets[1][..66], 100, &mut events);
    rx.receive(&packets[2][..512], 200, &mut events);
    rx.expire_reorder(1_200, &mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
    )));
    rx.expire_reorder(1_001_200, &mut events);
    assert!(fec_blocks(&events)[0].unrecovered);
    assert_eq!(rx.stats().packets_recovered, 0);
    assert!(frames(&events).is_empty());
}

#[test]
fn parity_alone_can_establish_a_tunnel_width_for_a_missing_first_shard() {
    for (wire, announced) in [
        (1280, 1360),
        (1264, 1360),
        (1312, 1392),
        (1296, 1392),
        (1024, 1024),
    ] {
        for size in [42, wire + 10] {
            let payload: Vec<_> = (0..size).map(|i| (i * 13) as u8).collect();
            let mut packets = Host::with_packet_size(wire).frame(&payload, 2);
            let data = packets.len() - 1;
            packets[data - 1].truncate(32 + (size + 8) % (wire - 16));
            if data == 1 {
                packets[1].truncate(32 + size + 8);
            }
            let mut rx = VideoReceiver::new(VideoConfig {
                packet_size: announced,
                ..config(0x1000)
            });
            let mut events = Vec::new();
            for packet in packets[1..].iter().rev() {
                rx.receive(packet, 1, &mut events);
            }
            assert_eq!(rx.stats().packets_recovered, 1);
            assert_eq!(frames(&events)[0].data(), payload, "{wire} vs {announced}");
        }
    }
}

#[test]
fn recovers_lost_data_from_parity() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1000));
    let mut events = Vec::new();
    let payload: Vec<u8> = (0..9000u32).map(|i| (i * 7) as u8).collect();
    let packets = host.frame(&payload, 2);
    for (i, packet) in packets.iter().enumerate() {
        if i != 0 && i != 3 {
            rx.receive(packet, 5, &mut events);
        }
    }
    let frames = frames(&events);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].data(), &payload[..]);
    assert_eq!(rx.stats().packets_recovered, 2);
    assert!(events
        .iter()
        .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::FecStatus(_)))));
}

fn fec_blocks(events: &[VideoEvent]) -> Vec<FecBlock> {
    events
        .iter()
        .filter_map(|e| match e {
            VideoEvent::Signal(VideoSignal::FecBlock(block)) => Some(*block),
            _ => None,
        })
        .collect()
}

#[test]
fn arrival_feedback_counts_every_datagram_once_enabled() {
    use rubylight_protocol::transport_feedback::{TransportFeedback, NOT_RECEIVED};
    let reports = |events: &[VideoEvent]| -> Vec<TransportFeedback> {
        events
            .iter()
            .filter_map(|e| match e {
                VideoEvent::Signal(VideoSignal::TransportFeedback(report)) => Some(report.clone()),
                _ => None,
            })
            .collect()
    };
    let payload: Vec<u8> = (0..9000u32).map(|i| (i * 7) as u8).collect();
    for enabled in [false, true] {
        let mut host = Host::new();
        let mut rx = VideoReceiver::new(config(0x1000));
        if enabled {
            rx.enable_transport_feedback();
        }
        let mut events = Vec::new();
        let first = host.frame(&payload, 2);
        for (i, packet) in first.iter().enumerate() {
            if i != 3 {
                rx.receive(packet, 1_000 + i as u64 * 100, &mut events);
            }
        }
        // The next frame, 60 ms later, sends the report on.
        for packet in host.frame(&payload, 2) {
            rx.receive(&packet, 61_000, &mut events);
        }
        let reports = reports(&events);
        if !enabled {
            assert!(reports.is_empty());
            continue;
        }
        assert_eq!(reports.len(), 1, "{reports:?}");
        let report = &reports[0];
        assert_eq!(report.stride, 1);
        assert_eq!(report.base_arrival_us, 1_000);
        assert!(report.entries.len() > first.len(), "{report:?}");
        assert_eq!(report.entries[3], NOT_RECEIVED);
        // The parity after the frame was rebuilt arrived too, though the queue dropped it.
        for (i, &entry) in report.entries[..first.len()].iter().enumerate() {
            if i != 3 {
                assert_eq!(u64::from(entry) * 4, i as u64 * 100, "{i}");
            }
        }
    }
}

#[test]
fn finished_blocks_are_counted_for_the_fec_report() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1000));
    let mut events = Vec::new();
    let payload: Vec<u8> = (0..9000u32).map(|i| (i * 7) as u8).collect();
    // Nine data shards and two parity: two lost and recovered.
    for (i, packet) in host.frame(&payload, 2).iter().enumerate() {
        if i != 0 && i != 3 {
            rx.receive(packet, 5, &mut events);
        }
    }
    let recovered = FecBlock {
        frame: 1,
        block_index: 0,
        block_count: 1,
        data_shards: 9,
        parity_shards: 2,
        arrived_shards: 9,
        missing_shards: 2,
        unrecovered: false,
    };
    assert_eq!(fec_blocks(&events), [recovered]);

    // Three lost are past the parity. The block ends when the reorder grace expires.
    events.clear();
    for (i, packet) in host.frame(&payload, 1).iter().enumerate() {
        if ![1, 4, 6].contains(&i) {
            rx.receive(packet, 6, &mut events);
        }
    }
    assert!(fec_blocks(&events).is_empty(), "still waiting for shards");
    for packet in host.frame(&payload, 1) {
        rx.receive(&packet, 7, &mut events);
    }
    rx.expire_reorder(1007, &mut events);
    let lost = FecBlock {
        frame: 2,
        arrived_shards: 8,
        missing_shards: 3,
        unrecovered: true,
        ..recovered
    };
    assert_eq!(fec_blocks(&events)[0], lost);

    // Complete with parity still on the way: only the shards up to the last arrival count.
    events.clear();
    let packets = host.frame(&payload, 1);
    for packet in &packets[..9] {
        rx.receive(packet, 1008, &mut events);
    }
    let early = FecBlock {
        frame: 4,
        arrived_shards: 9,
        missing_shards: 0,
        unrecovered: false,
        ..recovered
    };
    assert_eq!(fec_blocks(&events), [early]);
}

#[test]
fn lost_frame_requests_idr_without_rfi() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let mut events = Vec::new();
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 1, &mut events);
    }
    rx.frame_decoded(FrameType::Idr);
    let _lost = host.frame(&h264_p(100), 1);
    for packet in host.frame(&h264_p(100), 1) {
        rx.receive(&packet, 2, &mut events);
    }
    assert_eq!(frames(&events).len(), 1);
    assert!(events
        .iter()
        .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::RequestIdr))));
}

/// A stream that negotiated RFI whose decoder was replaced mid-stream by one that never asked
/// for it (a refused hardware decoder's fallback) recovers from a loss with a key frame, not an
/// invalidation the new decoder may not survive.
#[test]
fn a_lost_frame_after_rfi_is_given_up_requests_idr_not_an_invalidation() {
    let lose_one = |give_up: bool| {
        let mut host = Host::new();
        let mut rx = VideoReceiver::new(VideoConfig {
            rfi: true,
            ..config(0x1)
        });
        let mut events = Vec::new();
        for packet in host.frame(&h264_idr(), 2) {
            rx.receive(&packet, 1, &mut events);
        }
        rx.frame_decoded(FrameType::Idr);
        if give_up {
            rx.recover_with_idr_only();
        }
        let _lost = host.frame(&h264_p(100), 1);
        for packet in host.frame(&h264_p(100), 1) {
            rx.receive(&packet, 2, &mut events);
        }
        let invalidated = events
            .iter()
            .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::InvalidateFrames { .. })));
        let idr = events
            .iter()
            .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::RequestIdr)));
        (invalidated, idr, frames(&events).len())
    };
    assert!(lose_one(false).0, "with RFI a loss is invalidated");
    let (invalidated, idr, frames) = lose_one(true);
    assert!(
        !invalidated && idr,
        "after RFI is given up a loss asks for a key frame"
    );
    assert_eq!(frames, 1, "and waits for it");
}

#[test]
fn a_late_packet_in_a_block_without_parity_is_not_a_lost_frame() {
    // Retroid on Wi-Fi, November 1: with statistical FEC at 0 % a packet overtaken by the next
    // one was reported lost at once (missing=0 in the FEC report), and the frame was dropped.
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(VideoConfig {
        rfi: true,
        ..config(0x1)
    });
    let mut events = Vec::new();
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 1, &mut events);
    }
    rx.frame_decoded(FrameType::Idr);
    host.fec_percent = 0;
    let mut late = host.frame(&h264_p(5000), 1);
    assert_eq!(late.len(), 5);
    late.swap(1, 2);
    for packet in &late {
        rx.receive(packet, 2, &mut events);
    }
    let lost = |events: &[VideoEvent]| {
        events.iter().any(|e| {
            matches!(
                e,
                VideoEvent::Signal(VideoSignal::InvalidateFrames { .. } | VideoSignal::RequestIdr)
            )
        })
    };
    assert!(!lost(&events), "a late packet is not a loss");
    assert_eq!(frames(&events).len(), 2);
    assert!(fec_blocks(&events)
        .iter()
        .all(|b| b.missing_shards == 0 && !b.unrecovered));

    // A packet that never comes is reported once the next frame exhausts the grace.
    events.clear();
    let gone = host.frame(&h264_p(5000), 1);
    for (i, packet) in gone.iter().enumerate() {
        if i != 1 {
            rx.receive(packet, 3, &mut events);
        }
    }
    assert!(!lost(&events), "no guess without parity");
    for packet in host.frame(&h264_p(5000), 1) {
        rx.receive(&packet, 4, &mut events);
    }
    rx.expire_reorder(1004, &mut events);
    assert!(lost(&events));
    assert!(fec_blocks(&events)[0].unrecovered);

    // With parity, a persistent gap is reported before the following frame (on a
    // fresh receiver: the late packet above stops guesses for a while).
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(VideoConfig {
        rfi: true,
        ..config(0x1)
    });
    events.clear();
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 1, &mut events);
    }
    rx.frame_decoded(FrameType::Idr);
    let short = host.frame(&h264_p(5000), 1);
    assert_eq!(short.len(), 6);
    for (i, packet) in short.iter().enumerate() {
        if i != 1 && i != 2 {
            rx.receive(packet, 5, &mut events);
        }
    }
    rx.expire_reorder(1005, &mut events);
    assert!(lost(&events), "speculative loss with parity");
}

fn after_decoded_idr_with_rfi() -> (Host, VideoReceiver) {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(VideoConfig {
        rfi: true,
        ..config(0x1)
    });
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 1_000, &mut Vec::new());
    }
    rx.frame_decoded(FrameType::Idr);
    (host, rx)
}

#[test]
fn a_speculative_invalidation_does_not_discard_a_complete_or_repaired_frame() {
    // Let one more data packet than parity can repair arrive late. With five data
    // packets and one parity packet, the order is 0, 3, 4, 1, 2, 5.
    for (count, fec, missing) in [
        (5, 20, false),
        (5, 20, true),
        (15, 10, false),
        (30, 5, false),
    ] {
        let (mut host, mut rx) = after_decoded_idr_with_rfi();
        host.fec_percent = fec;
        let mut events = Vec::new();
        let payload = h264_p(count * (PACKET_SIZE - 16) - 16);
        let packets = host.frame(&payload, 1);
        let late = packets.len() - count + 1;
        let order = [0]
            .into_iter()
            .chain(late + 1..count)
            .chain(1..=late)
            .chain(count..packets.len());
        for (arrival, index) in order.enumerate() {
            if missing && index == 1 {
                continue;
            }
            // Every packet was a separate socket read.
            let now = 17_000 + 40 * arrival as u64;
            rx.receive_in_batch(&packets[index], now, true, &mut events);
            assert_eq!(
                rx.stats().frame_drops,
                0,
                "a drop arms the post-loss freeze"
            );
        }
        assert!(!events.iter().any(|e| matches!(
            e,
            VideoEvent::Signal(VideoSignal::InvalidateFrames { .. } | VideoSignal::RequestIdr)
        )));
        assert_eq!(rx.stats().packets_recovered, u64::from(missing));
        assert_eq!(frames(&events).len(), 1);
        let completed = count - 1 + usize::from(missing);
        assert_eq!(
            frames(&events)[0].enqueue_time_us,
            17_000 + 40 * completed as u64
        );
        assert_eq!(&frames(&events)[0].data()[..payload.len()], &payload);
        // A normal inter frame can follow without an anchor from the host.
        for packet in host.frame(&h264_p(100), 1) {
            rx.receive(&packet, 34_000, &mut events);
        }
        assert_eq!(frames(&events).len(), 2);
        assert_eq!(rx.stats().frame_drops, 0);
    }
}

#[test]
fn a_wide_reorder_across_reads_does_not_invalidate_a_good_frame() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    let payload = h264_p(8800);
    let packets = host.frame(&payload, 1);
    for (n, index) in [0, 5, 1, 2, 3, 4, 6, 7, 8].into_iter().enumerate() {
        rx.receive_in_batch(&packets[index], 17_000 + 40 * n as u64, true, &mut events);
    }
    assert_eq!(frames(&events).len(), 1);
    assert_eq!(&frames(&events)[0].data()[..payload.len()], payload);
    assert_eq!(frames(&events)[0].enqueue_time_us, 17_320);
    assert_eq!(rx.stats().frame_drops, 0);
    assert!(!events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { .. } | VideoSignal::RequestIdr)
    )));
}

#[test]
fn even_a_reported_gap_can_still_be_repaired_before_the_frame_is_retired() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    let payload = h264_p(5000);
    let packets = host.frame(&payload, 1);
    for i in [0, 3, 4, 5] {
        rx.receive_in_batch(&packets[i], 17_000, true, &mut events);
    }
    assert_eq!(rx.reorder_deadline_us(), Some(18_000));
    rx.expire_reorder(18_000, &mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
    )));
    assert_eq!(rx.stats().frame_drops, 0);
    rx.receive_in_batch(&packets[1], 18_050, true, &mut events);
    assert_eq!(rx.stats().packets_recovered, 1);
    assert_eq!(&frames(&events)[0].data()[..payload.len()], payload);
    assert_eq!(rx.reorder_deadline_us(), None);
}

#[test]
fn an_unanswered_speculative_invalidation_retries_an_idr_while_idle() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    let packets = host.frame(&h264_p(5000), 1);
    for i in [0, 4, 5] {
        rx.receive(&packets[i], 17_000, &mut events);
    }
    rx.expire_reorder(18_000, &mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
    )));
    assert_eq!(rx.stats().frame_drops, 0);
    let due = rx.reorder_deadline_us().expect("idle retry after RFI");
    assert!((18_001..=1_017_000).contains(&due));
    events.clear();
    rx.expire_reorder(due - 1, &mut events);
    assert!(events.is_empty());
    rx.expire_reorder(due, &mut events);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, VideoEvent::Signal(VideoSignal::RequestIdr)))
            .count(),
        1
    );
    assert_eq!(rx.stats().frame_drops, 1);
    // The session's normal confirmed-loss backstop now owns further retries.
    assert_eq!(rx.reorder_deadline_us(), None);
}

#[test]
fn a_speculative_invalidation_still_reports_real_loss_early_and_only_once() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    let packets = host.frame(&h264_p(5000), 1);
    rx.receive_in_batch(&packets[0], 17_000, true, &mut events);
    rx.receive_in_batch(&packets[3], 17_040, true, &mut events);
    let requests = |events: &[VideoEvent]| {
        events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
                )
            })
            .count()
    };
    assert_eq!(requests(&events), 0);
    rx.receive_in_batch(&packets[4], 18_041, true, &mut events);
    assert_eq!(
        requests(&events),
        1,
        "a persistent gap is reported before parity"
    );
    rx.receive_in_batch(&packets[5], 18_100, true, &mut events);
    let repair = host.frame(&h264_p(2000), 5);
    rx.receive(&repair[0], 34_000, &mut events);
    assert_eq!(rx.stats().frame_drops, 0);
    for packet in &repair[1..] {
        rx.receive(packet, 34_100, &mut events);
    }
    rx.expire_reorder(35_000, &mut events);
    assert_eq!(rx.stats().frame_drops, 1, "confirmed after the grace");
    assert_eq!(requests(&events), 1);
    assert_eq!(frames(&events).len(), 1);
    assert!(frames(&events)[0].after_invalidation);
}

/// Early loss requests for `frame` alone.
fn early_requests(events: &[VideoEvent], frame: u32) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(event, VideoEvent::Signal(VideoSignal::InvalidateFrames { first, last })
                if (*first, *last) == (frame, frame))
        })
        .count()
}

/// Stamps a frame's packets with a 90 kHz RTP time, as the host does.
fn stamped(mut packets: Vec<Vec<u8>>, seconds: u32) -> Vec<Vec<u8>> {
    for packet in &mut packets {
        packet[4..8].copy_from_slice(&(seconds * 90_000).to_be_bytes());
    }
    packets
}

#[test]
fn a_loss_after_a_plain_reorder_is_still_reported_early() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    // Frame 2: two packets swap places. Nothing was lost and nothing is asked.
    let packets = host.frame(&h264_p(5000), 1);
    for (n, index) in [0, 2, 1, 3, 4, 5, 6].into_iter().enumerate() {
        if let Some(packet) = packets.get(index) {
            rx.receive_in_batch(packet, 17_000 + 40 * n as u64, true, &mut events);
        }
    }
    assert_eq!(frames(&events).len(), 1);
    assert_eq!(early_requests(&events, 2), 0);
    assert_eq!(rx.reorder_deadline_us(), None);

    // Frame 3 loses more than its parity repairs: asked after the 1 ms grace, without
    // waiting for the next frame.
    let packets = host.frame(&h264_p(5000), 1);
    for index in [0, 3, 4, 5] {
        rx.receive_in_batch(&packets[index], 34_000, true, &mut events);
    }
    assert_eq!(rx.reorder_deadline_us(), Some(35_000));
    rx.expire_reorder(34_999, &mut events);
    assert_eq!(early_requests(&events, 3), 0, "inside the grace");
    rx.expire_reorder(35_000, &mut events);
    assert_eq!(early_requests(&events, 3), 1);
}

#[test]
fn a_reorder_every_frame_asks_for_nothing_inside_the_grace() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    for frame in 0..200u64 {
        let packets = host.frame(&h264_p(5000), 1);
        let at = 17_000 + 16_667 * frame;
        // The gap passes the parity for 900 us, then the late packets arrive.
        for (index, late) in [(0, 0), (3, 40), (4, 80), (1, 900), (2, 940), (5, 980)] {
            rx.receive_in_batch(&packets[index], at + late, true, &mut events);
            rx.expire_reorder(at + late, &mut events);
        }
    }
    assert_eq!(frames(&events).len(), 200);
    assert_eq!(rx.stats().frame_drops, 0);
    assert!(!events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { .. } | VideoSignal::RequestIdr)
    )));
}

#[test]
fn each_wrong_prediction_stops_early_requests_for_five_minutes() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    // Sends one frame at `seconds` with a gap that outlasts the grace. Returns whether the
    // client asked early. The late packets then complete it.
    let mut late_frame = |frame: u32, seconds: u32| {
        let packets = stamped(host.frame(&h264_p(5000), 1), seconds);
        let at = u64::from(seconds) * 1_000_000;
        for index in [0, 3, 4] {
            rx.receive_in_batch(&packets[index], at, true, &mut events);
        }
        rx.expire_reorder(at + 1_000, &mut events);
        let asked = early_requests(&events, frame) == 1;
        for index in [1, 2, 5] {
            rx.receive_in_batch(&packets[index], at + 3_000, true, &mut events);
        }
        asked
    };
    assert!(late_frame(2, 1), "the first gap is predicted lost");
    // The prediction was wrong. Reordering this long goes on, nothing more is asked, and the
    // pause runs from the wrong prediction, not from the last reordered packet.
    for (frame, seconds) in [(3, 2), (4, 150), (5, 301)] {
        assert!(!late_frame(frame, seconds), "paused at {seconds} s");
    }
    assert!(late_frame(6, 302), "predicts again after the pause");
    for (frame, seconds) in [(7, 303), (8, 602)] {
        assert!(!late_frame(frame, seconds), "paused again at {seconds} s");
    }
    assert!(late_frame(9, 603));
    assert_eq!(frames(&events).len(), 8, "every frame completed");
    assert_eq!(rx.stats().frame_drops, 0);
}

/// Older Sunshine hosts leave every RTP timestamp at zero.
#[test]
fn the_pause_after_a_wrong_prediction_ends_without_rtp_timestamps() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    for (frame, seconds, asks) in [(2, 1u64, true), (3, 300, false), (4, 302, true)] {
        let packets = stamped(host.frame(&h264_p(5000), 1), 0);
        let at = seconds * 1_000_000;
        for index in [0, 3, 4] {
            rx.receive_in_batch(&packets[index], at, true, &mut events);
        }
        rx.expire_reorder(at + 1_000, &mut events);
        assert_eq!(early_requests(&events, frame) == 1, asks, "at {seconds} s");
        for index in [1, 2, 5] {
            rx.receive_in_batch(&packets[index], at + 3_000, true, &mut events);
        }
    }
    assert_eq!(frames(&events).len(), 3, "every frame completed");
}

#[test]
fn loss_of_the_whole_tail_is_confirmed_when_the_next_block_exhausts_its_grace() {
    let (mut host, mut rx) = after_decoded_idr_with_rfi();
    let mut events = Vec::new();
    let packets = host.frame(&h264_p(5000), 1);
    rx.receive_in_batch(&packets[0], 17_000, false, &mut events);
    rx.receive_in_batch(&packets[3], 17_040, true, &mut events);
    assert_eq!(rx.stats().frame_drops, 0);

    let next = host.frame(&h264_p(5000), 1);
    rx.receive_in_batch(&next[0], 17_200, true, &mut events);
    assert_eq!(rx.stats().frame_drops, 0);
    rx.expire_reorder(18_199, &mut events);
    assert_eq!(rx.stats().frame_drops, 0);
    rx.expire_reorder(18_200, &mut events);
    assert_eq!(rx.stats().frame_drops, 1);
    assert_eq!(rx.reorder_deadline_us(), None);
    assert!(events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
    )));
}

#[test]
fn encrypted_packets_decrypt() {
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    let key = [7u8; 16];
    let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(&key));
    let mut host = Host::new();
    let mut cfg = config(0x1000);
    cfg.encryption_key = Some(key);
    let mut rx = VideoReceiver::new(cfg);
    let mut events = Vec::new();
    let payload = vec![0x5a; 2000];
    for (n, mut packet) in host.frame(&payload, 2).into_iter().enumerate() {
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&(n as u64).to_le_bytes());
        let tag = cipher
            .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], &mut packet)
            .unwrap();
        let mut datagram = iv.to_vec();
        datagram.extend_from_slice(&1u32.to_le_bytes());
        datagram.extend_from_slice(&tag);
        datagram.extend_from_slice(&packet);
        if n == 1 {
            let mut forged = datagram.clone();
            forged[40] ^= 1;
            rx.receive(&forged, 1, &mut events);
        }
        rx.receive(&datagram, 1, &mut events);
    }
    assert_eq!(frames(&events)[0].data(), &payload[..]);
    assert_eq!(rx.stats().decrypt_failures, 1);
}

#[test]
fn pyrowave_records_build_an_envelope() {
    let mut host = Host::new();
    let mut cfg = config(0x01_0000);
    cfg.pyrowave_records = true;
    let mut rx = VideoReceiver::new(cfg);
    let mut events = Vec::new();
    let payload = vec![3u8; 2500];
    let packets = host.frame(&payload, 2);
    let count = packets.len();
    for packet in &packets {
        rx.receive(packet, 9, &mut events);
    }
    let frames = frames(&events);
    assert_eq!(frames.len(), 1);
    let data = frames[0].data();
    assert_eq!(&data[..4], &[0, 0, 0, 0]);
    let first_len = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let first_flags = u32::from_le_bytes(data[8..12].try_into().unwrap());
    assert_eq!(first_len, PACKET_SIZE - 16);
    assert_eq!(first_flags, depacketizer::PYRO_PACKET_FRAME_START);
    assert!(count >= 3);
}

#[test]
fn jumbo_pyrowave_packets_build_a_frame() {
    let mut host = Host::with_packet_size(8192);
    let mut cfg = config(0x01_0000);
    cfg.packet_size = 8192;
    cfg.pyrowave_records = true;
    // 212 data shards plus 20 % parity stay within one FEC block. The 6 MB frame above stock's
    // cap is covered by pyrowave::tests and by the frame cap below.
    let max_frame = depacketizer::Depacketizer::new(&cfg).max_frame_bytes();
    assert_eq!(max_frame, 4092 * 8192, "4092 packets of the negotiated size");
    let mut rx = VideoReceiver::new(cfg);
    let mut events = Vec::new();
    let payload: Vec<u8> = (0..1_700_000u32).map(|i| (i % 251) as u8).collect();
    let packets = host.frame(&payload, 2);
    for packet in &packets {
        rx.receive(packet, 9, &mut events);
    }
    let frames = frames(&events);
    assert_eq!(frames.len(), 1);
    let data = frames[0].data();
    let first_len = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    assert_eq!(first_len, 8192 - 16);
    assert_eq!(rx.stats().frame_drops, 0);
}

#[test]
fn receive_buffer_size() {
    assert_eq!(recv_buffer_size(20_000, 1392), 4096 * 1408);
    assert_eq!(recv_buffer_size(2_000_000, 1392), 30_000_000);
    assert_eq!(recv_buffer_size(u32::MAX, 1392), 64 * 1024 * 1024);
    // A jumbo 8192-byte stream asks for 8160 bytes a packet after encryption: about 33.5 MB.
    assert_eq!(recv_buffer_size(20_000, 8160), 4096 * 8176);
    assert_eq!(recv_buffer_size(2_000_000, 8160), 4096 * 8176);
    assert_eq!(recv_buffer_size(u32::MAX, 8160), 64 * 1024 * 1024);
}

#[test]
fn fec_status_wire_format() {
    let status = FecStatus {
        frame_index: 0x01020304,
        highest_received_sequence: 0x0506,
        block_count: 3,
        ..FecStatus::default()
    };
    let bytes = status.to_bytes();
    assert_eq!(&bytes[..6], &[1, 2, 3, 4, 5, 6]);
    assert_eq!(bytes[20], 3);
}

/// A decode queue that hands frames back while `full`.
#[derive(Default)]
struct BoundedSink {
    full: bool,
    events: Vec<VideoEvent>,
}

impl VideoSink for BoundedSink {
    fn frame(&mut self, frame: Frame) -> Result<(), Frame> {
        if self.full {
            return Err(frame);
        }
        self.events.push(VideoEvent::Frame(frame));
        Ok(())
    }

    fn flush_frames(&mut self) -> usize {
        self.events.flush_frames()
    }

    fn signal(&mut self, signal: VideoSignal) {
        self.events.signal(signal);
    }
}

/// A decoder that falls behind overflows the queue; that frame, the queued frames flushed with
/// it and the P-frames dropped until the key frame it asked for are decoder drops, not network
/// loss, and the host still gets the key frame request.
#[test]
fn decode_queue_overflow_counts_decoder_drops_not_network_loss() {
    const P_FRAMES: u64 = 4;
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let mut sink = BoundedSink::default();
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 1, &mut sink);
    }
    rx.frame_decoded(FrameType::Idr);

    sink.full = true;
    for packet in host.frame(&h264_p(100), 1) {
        rx.receive(&packet, 2, &mut sink);
    }
    assert!(sink
        .events
        .iter()
        .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::RequestIdr))));
    sink.full = false;
    for _ in 0..P_FRAMES {
        for packet in host.frame(&h264_p(100), 1) {
            rx.receive(&packet, 3, &mut sink);
        }
    }
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 4, &mut sink);
    }

    let stats = rx.stats();
    assert_eq!(stats.frame_drops, 0);
    assert_eq!(stats.decoder_drops, P_FRAMES + 2);
    let delivered = frames(&sink.events);
    assert_eq!(delivered.len(), 1, "the queue flush leaves only the key frame");
    assert_eq!(delivered[0].frame_type, FrameType::Idr);

    // A later network loss is network loss again.
    let _lost = host.frame(&h264_p(100), 1);
    for packet in host.frame(&h264_p(100), 1) {
        rx.receive(&packet, 5, &mut sink);
    }
    assert!(rx.stats().frame_drops >= 1);
    assert_eq!(rx.stats().decoder_drops, P_FRAMES + 2);
}

/// Network loss while waiting for the key frame after an overflow stays network loss
/// (nightjar#80 review): a Wi-Fi burst that keeps losing frames must still read as loss so the
/// automatic bitrate comes down.
#[test]
fn a_frame_lost_after_a_decode_queue_overflow_is_network_loss() {
    const P_FRAMES: u64 = 3;
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let mut sink = BoundedSink::default();
    for packet in host.frame(&h264_idr(), 2) {
        rx.receive(&packet, 1, &mut sink);
    }
    rx.frame_decoded(FrameType::Idr);

    sink.full = true;
    for packet in host.frame(&h264_p(100), 1) {
        rx.receive(&packet, 2, &mut sink);
    }
    sink.full = false;
    // The overflowing frame and the flushed key frame.
    assert_eq!(rx.stats().decoder_drops, 2);
    assert_eq!(rx.stats().frame_drops, 0);

    let _lost = host.frame(&h264_p(100), 1);
    for _ in 0..P_FRAMES {
        for packet in host.frame(&h264_p(100), 1) {
            rx.receive(&packet, 3, &mut sink);
        }
    }

    let stats = rx.stats();
    assert_eq!(stats.decoder_drops, 2, "nothing after the loss is the decoder's");
    assert!(stats.frame_drops > P_FRAMES, "the lost frame and the wait after it are loss");
}

/// Takes the one frame `packets` complete.
fn one_frame(rx: &mut VideoReceiver, packets: Vec<Vec<u8>>) -> Frame {
    let mut events = Vec::new();
    for packet in packets {
        rx.receive(&packet, 1, &mut events);
    }
    let mut frames = events.into_iter().filter_map(|e| match e {
        VideoEvent::Frame(f) => Some(f),
        _ => None,
    });
    let frame = frames.next().expect("a frame");
    assert!(frames.next().is_none());
    frame
}

/// Every completed frame carries FFmpeg's padding of zero bytes after its data, inside the same
/// allocation, so a decoder can take the bytes by reference without copying them out.
#[test]
fn completed_frames_carry_zeroed_padding_after_their_data() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let idr = h264_idr();
    let frame = one_frame(&mut rx, host.frame(&idr, 2));
    let shared = frame.shared_data();
    assert_eq!(shared.as_slice(), frame.data());
    let padded = shared.padded();
    assert_eq!(padded.len(), frame.data().len() + FRAME_PADDING);
    assert_eq!(&padded[..frame.data().len()], frame.data());
    assert!(padded[frame.data().len()..].iter().all(|&b| b == 0));
    assert_eq!(padded.as_ptr(), frame.data().as_ptr(), "the same bytes, not a copy");
    // A recycled storage written with a longer frame and then a shorter one is padded again:
    // the shorter frame's padding overwrites the longer frame's bytes.
    drop(shared);
    rx.recycle(frame);
    let long = one_frame(&mut rx, host.frame(&h264_p(5000), 1));
    rx.recycle(long);
    let short = one_frame(&mut rx, host.frame(&h264_p(10), 1));
    let shared = short.shared_data();
    assert!(shared.padded()[short.data().len()..].iter().all(|&b| b == 0));
    assert!(Frame::default().shared_data().padded().iter().all(|&b| b == 0), "an empty frame too");
}

/// A frame's bytes a decoder still holds when the frame is recycled stay intact for it, and are
/// not handed to the next frame; storage nobody holds is reused.
#[test]
fn bytes_held_past_recycling_are_never_reused() {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let idr = h264_idr();
    let frame = one_frame(&mut rx, host.frame(&idr, 2));
    let held = frame.shared_data();
    assert!(!held.unshared());
    let address = held.as_slice().as_ptr();
    rx.recycle(frame);
    assert!(held.unshared(), "the receiver let go of its reference");
    for _ in 0..3 {
        let next = one_frame(&mut rx, host.frame(&h264_p(3000), 1));
        assert_ne!(next.data().as_ptr(), address, "held bytes are not reused");
        rx.recycle(next);
    }
    assert_eq!(&held.as_slice()[..idr.len()], &idr[..], "and stay as they were");

    // Through a raw reference, as an FFmpeg free callback holds it.
    let frame = one_frame(&mut rx, host.frame(&h264_p(2000), 1));
    let raw = frame.shared_data().into_raw();
    rx.recycle(frame);
    // SAFETY: from into_raw above, given back once.
    let back = unsafe { FrameBytes::from_raw(raw) };
    assert!(back.unshared());
    drop(back);

    // Storage nobody holds goes back to the pool and is reused.
    let frame = one_frame(&mut rx, host.frame(&h264_p(2000), 1));
    let address = frame.data().as_ptr();
    rx.recycle(frame);
    let next = one_frame(&mut rx, host.frame(&h264_p(2000), 1));
    let reused = next.data().as_ptr() == address;
    rx.recycle(next);
    let after = one_frame(&mut rx, host.frame(&h264_p(2000), 1));
    assert!(reused || after.data().as_ptr() == address, "unheld storage comes back");
}

#[test]
fn forged_encrypted_datagram_does_not_move_transport_feedback_base() {
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_protocol::transport_feedback::TransportFeedback;

    let key = [7u8; 16];
    let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(&key));
    let mut host = Host::new();
    let mut cfg = config(0x1000);
    cfg.encryption_key = Some(key);
    let mut rx = VideoReceiver::new(cfg);
    rx.enable_transport_feedback();
    let mut events = Vec::new();
    let payload = vec![0x5a; 2000];
    let packets = host.frame(&payload, 2);
    let mut seq = 0u64;
    let encrypt = |mut pkt: Vec<u8>, n: u64, frame_num: u32| {
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&n.to_le_bytes());
        let tag = cipher
            .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], &mut pkt)
            .unwrap();
        let mut out = iv.to_vec();
        out.extend_from_slice(&frame_num.to_le_bytes());
        out.extend_from_slice(&tag);
        out.extend_from_slice(&pkt);
        out
    };
    for pkt in packets {
        rx.receive(&encrypt(pkt, seq, 1), 1_000 + seq * 100, &mut events);
        seq += 1;
    }
    // Forged datagram advertising a huge packet id (+20_000) and current frame fails GCM auth and is ignored by tally.
    let mut forged = vec![0u8; 64];
    forged[..2].copy_from_slice(&20_000u16.to_le_bytes());
    forged[12..16].copy_from_slice(&2u32.to_le_bytes());
    rx.receive(&forged, 2_000, &mut events);
    for pkt in host.frame(&payload, 2) {
        rx.receive(&encrypt(pkt, seq, 2), 61_000, &mut events);
        seq += 1;
    }
    assert_eq!(rx.stats().decrypt_failures, 1);
    let reports: Vec<&TransportFeedback> = events
        .iter()
        .filter_map(|e| match e {
            VideoEvent::Signal(VideoSignal::TransportFeedback(r)) => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].base, 0);
}

#[test]
fn encrypted_gf8_trailing_parity_is_tallied_in_transport_feedback() {
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_protocol::transport_feedback::{NOT_RECEIVED, TransportFeedback};

    let key = [9u8; 16];
    let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(&key));
    let mut host = Host::new();
    let mut cfg = config(0x1000);
    cfg.encryption_key = Some(key);
    let mut rx = VideoReceiver::new(cfg);
    rx.enable_transport_feedback();
    let mut events = Vec::new();
    // 5000 bytes -> 6 data shards + 2 trailing FEC parity shards (20% FEC).
    let payload = vec![0x3c; 5000];
    let frame1 = host.frame(&payload, 2);
    let frame2 = host.frame(&payload, 1);
    let mut seq = 0u64;
    let encrypt = |mut pkt: Vec<u8>, n: u64, frame_num: u32| {
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&n.to_le_bytes());
        let tag = cipher
            .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], &mut pkt)
            .unwrap();
        let mut out = iv.to_vec();
        out.extend_from_slice(&frame_num.to_le_bytes());
        out.extend_from_slice(&tag);
        out.extend_from_slice(&pkt);
        out
    };
    let frame1_len = frame1.len();
    for pkt in frame1 {
        rx.receive(&encrypt(pkt, seq, 1), 1_000 + seq * 100, &mut events);
        seq += 1;
    }
    for pkt in frame2 {
        rx.receive(&encrypt(pkt, seq, 2), 61_000 + seq * 100, &mut events);
        seq += 1;
    }
    assert_eq!(rx.stats().decrypt_failures, 0);
    assert_eq!(frames(&events).len(), 2);
    let reports: Vec<&TransportFeedback> = events
        .iter()
        .filter_map(|e| match e {
            VideoEvent::Signal(VideoSignal::TransportFeedback(r)) => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].base, 0);
    assert!(
        reports[0].entries.len() >= frame1_len,
        "report should cover all data and trailing parity shards of frame 1: {:?}",
        reports[0]
    );
    assert!(
        !reports[0].entries.contains(&NOT_RECEIVED),
        "trailing encrypted FEC parity shards must not be reported as NOT_RECEIVED (0xFFFF): {:?}",
        reports[0].entries
    );
}

#[test]
fn encrypted_gf16_trailing_parity_pre_drops_without_feedback_and_tallies_with_feedback() {
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_protocol::fec_gf16::{
        BlockHeader, HEADER_OFFSET, MULTI_FEC_FLAG_GF16, MULTI_FEC_FLAGS_OFFSET, PAYLOAD_OFFSET,
    };
    use rubylight_protocol::transport_feedback::{NOT_RECEIVED, TransportFeedback};

    let build_gf16_frame = |frame_no: u32, payload: &[u8]| -> Vec<Vec<u8>> {
        let slice = 64usize;
        let total = payload.len() + 8;
        let mut bytes = vec![1, 0, 0, 2];
        let last = total % slice;
        bytes.extend_from_slice(&((if last == 0 { slice } else { last }) as u16).to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(payload);
        bytes.resize(total.div_ceil(slice) * slice, 0);
        let data: Vec<&[u8]> = bytes.chunks(slice).collect();
        let parity_count = 1usize;
        let mut enc =
            reed_solomon_simd::ReedSolomonEncoder::new(data.len(), parity_count, slice).unwrap();
        for shard in &data {
            enc.add_original_shard(shard).unwrap();
        }
        let parity: Vec<Vec<u8>> = enc
            .encode()
            .unwrap()
            .recovery_iter()
            .map(<[u8]>::to_vec)
            .collect();
        data.iter()
            .copied()
            .chain(parity.iter().map(Vec::as_slice))
            .enumerate()
            .map(|(i, body)| {
                let mut pkt = vec![0u8; PAYLOAD_OFFSET + slice];
                pkt[0] = 0x90;
                pkt[20..24].copy_from_slice(&frame_no.to_le_bytes());
                pkt[MULTI_FEC_FLAGS_OFFSET] = 0x10 | MULTI_FEC_FLAG_GF16;
                let hdr = BlockHeader {
                    shard_index: i as u16,
                    data_shards: data.len() as u16,
                    parity_shards: parity_count as u16,
                    block_index: 0,
                    block_count: 1,
                };
                pkt[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(&hdr.encode());
                pkt[PAYLOAD_OFFSET..].copy_from_slice(body);
                pkt
            })
            .collect()
    };

    let key = [11u8; 16];
    let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(&key));
    let encrypt = |mut pkt: Vec<u8>, n: u64, frame_num: u32| {
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&n.to_le_bytes());
        let tag = cipher
            .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], &mut pkt)
            .unwrap();
        let mut out = iv.to_vec();
        out.extend_from_slice(&frame_num.to_le_bytes());
        out.extend_from_slice(&tag);
        out.extend_from_slice(&pkt);
        out
    };

    let payload = vec![0x42; 100];
    // 1. Without TransportFeedback: trailing parity for a finished GF(2^16) frame is pre-dropped
    //    before AEAD decryption (so a tampered tag does not even invoke decrypt / bump failures).
    let mut cfg = config(0x1000);
    cfg.encryption_key = Some(key);
    let mut rx = VideoReceiver::new(cfg.clone());
    rx.enable_gf16();
    let mut events = Vec::new();
    let pkts = build_gf16_frame(1, &payload);
    assert_eq!(pkts.len(), 3);
    rx.receive(&encrypt(pkts[0].clone(), 0, 1), 1_000, &mut events);
    rx.receive(&encrypt(pkts[1].clone(), 1, 1), 1_100, &mut events);
    assert_eq!(frames(&events).len(), 1);
    let mut tampered_parity = encrypt(pkts[2].clone(), 2, 1);
    tampered_parity[20] ^= 0xFF;
    rx.receive(&tampered_parity, 1_200, &mut events);
    assert_eq!(
        rx.stats().decrypt_failures,
        0,
        "trailing GF(2^16) parity should pre-drop before AEAD when feedback is disabled"
    );

    // A socket slot is consumed synchronously, including authentication failures.
    // A future frame held in lookahead must survive immediate slot reuse.
    let mut slot_rx = VideoReceiver::new(cfg.clone());
    slot_rx.enable_gf16();
    slot_rx.enable_transport_feedback();
    let mut slot_events = Vec::new();
    let mut feed = |rx: &mut VideoReceiver, mut bytes: Vec<u8>, at: u64| {
        let header = bytes[..ENC_VIDEO_HEADER_SIZE].to_vec();
        let mut packet = Some(ReceiveDatagram::Slot(&mut bytes));
        while rx.receive_step(packet.take(), at, true, false, &mut slot_events) {}
        assert_eq!(header, bytes[..ENC_VIDEO_HEADER_SIZE]);
        bytes.fill(0xcc);
    };
    let mut invalid = encrypt(pkts[0].clone(), 0, 1);
    invalid[16] ^= 1;
    feed(&mut slot_rx, invalid, 999);
    assert_eq!(slot_rx.stats().decrypt_failures, 1);
    assert!(
        slot_rx
            .gf16
            .as_ref()
            .unwrap()
            .assembler
            .current_frame()
            .is_none()
    );
    feed(&mut slot_rx, encrypt(pkts[0].clone(), 1, 1), 1_000);
    assert!(slot_rx.pools.packets.is_empty());
    let future = build_gf16_frame(2, &payload);
    feed(&mut slot_rx, encrypt(future[0].clone(), 2, 2), 1_050);
    assert_eq!(slot_rx.lookahead.len(), 1);
    feed(&mut slot_rx, encrypt(pkts[1].clone(), 3, 1), 1_100);
    feed(&mut slot_rx, encrypt(future[1].clone(), 4, 2), 1_150);
    assert_eq!(frames(&slot_events).len(), 2);
    assert!(
        frames(&slot_events)
            .iter()
            .all(|frame| frame.data() == payload)
    );

    // 2. With TransportFeedback: trailing parity is authenticated and tallied with zero 0xFFFF.
    let mut rx_fb = VideoReceiver::new(cfg);
    rx_fb.enable_gf16();
    rx_fb.enable_transport_feedback();
    let mut fb_events = Vec::new();
    for (i, pkt) in pkts.iter().enumerate() {
        rx_fb.receive(
            &encrypt(pkt.clone(), i as u64, 1),
            1_000 + (i as u64) * 100,
            &mut fb_events,
        );
    }
    for (i, pkt) in build_gf16_frame(2, &payload).into_iter().enumerate() {
        rx_fb.receive(
            &encrypt(pkt, (pkts.len() + i) as u64, 2),
            61_000 + (i as u64) * 100,
            &mut fb_events,
        );
    }
    let reports: Vec<&TransportFeedback> = fb_events
        .iter()
        .filter_map(|e| match e {
            VideoEvent::Signal(VideoSignal::TransportFeedback(r)) => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(reports.len(), 1);
    assert!(
        !reports[0].entries.contains(&NOT_RECEIVED),
        "trailing GF(2^16) parity must be tallied when feedback is enabled: {:?}",
        reports[0].entries
    );

    // 3. Unencrypted GF(2^16) bypasses packet-pool copy and assembles frames directly.
    let mut rx_plain = VideoReceiver::new(config(0x1000));
    rx_plain.enable_gf16();
    let mut plain_events = Vec::new();
    for pkt in &pkts {
        rx_plain.receive(pkt, 2_000, &mut plain_events);
    }
    assert_eq!(frames(&plain_events).len(), 1);
    assert_eq!(frames(&plain_events)[0].data(), payload.as_slice());
}

fn gf16_test_frame(
    seq: &mut u16,
    frame_no: u32,
    payload: &[u8],
    kind: u8,
    slice: usize,
    per_block: usize,
    percent: usize,
) -> Vec<Vec<u8>> {
    use rubylight_protocol::fec_gf16::{
        BlockHeader, HEADER_OFFSET, MULTI_FEC_FLAG_GF16, MULTI_FEC_FLAGS_OFFSET, PAYLOAD_OFFSET,
    };

    let total = payload.len() + 8;
    let mut bytes = vec![1, 7, 0, kind];
    let last = total % slice;
    bytes.extend_from_slice(&((if last == 0 { slice } else { last }) as u16).to_le_bytes());
    bytes.extend_from_slice(&[0, 0]);
    bytes.extend_from_slice(payload);
    bytes.resize(total.div_ceil(slice) * slice, 0);
    let shards: Vec<&[u8]> = bytes.chunks(slice).collect();
    let blocks: Vec<&[&[u8]]> = shards.chunks(per_block).collect();
    let mut packets = Vec::new();
    for (block_index, data) in blocks.iter().enumerate() {
        let parity_count = if percent == 0 {
            0
        } else {
            (data.len() * percent).div_ceil(100)
        };
        let parity: Vec<Vec<u8>> = if parity_count == 0 {
            Vec::new()
        } else {
            let mut enc =
                reed_solomon_simd::ReedSolomonEncoder::new(data.len(), parity_count, slice)
                    .unwrap();
            for shard in data.iter() {
                enc.add_original_shard(shard).unwrap();
            }
            enc.encode()
                .unwrap()
                .recovery_iter()
                .map(<[u8]>::to_vec)
                .collect()
        };
        for (i, body) in data
            .iter()
            .copied()
            .chain(parity.iter().map(Vec::as_slice))
            .enumerate()
        {
            let mut pkt = vec![0u8; PAYLOAD_OFFSET + slice];
            pkt[0] = 0x90;
            pkt[2..4].copy_from_slice(&seq.to_be_bytes());
            *seq = seq.wrapping_add(1);
            pkt[20..24].copy_from_slice(&frame_no.to_le_bytes());
            pkt[28..32].copy_from_slice(&((percent as u32) << 4).to_le_bytes());
            pkt[MULTI_FEC_FLAGS_OFFSET] = 0x10 | MULTI_FEC_FLAG_GF16;
            let hdr = BlockHeader {
                shard_index: i as u16,
                data_shards: data.len() as u16,
                parity_shards: parity_count as u16,
                block_index: block_index as u8,
                block_count: blocks.len() as u8,
            };
            pkt[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(&hdr.encode());
            pkt[PAYLOAD_OFFSET..].copy_from_slice(body);
            packets.push(pkt);
        }
    }
    packets
}

#[test]
fn gf16_clean_gap_invalidates_immediately_and_emits_fec_status() {
    let mut cfg = config(0x1);
    cfg.rfi = true;
    let mut rx = VideoReceiver::new(cfg);
    rx.enable_gf16();
    let mut seq = 100u16;

    // Frame 1: clean IDR -> must emit no FecStatus.
    let f1 = gf16_test_frame(&mut seq, 1, &h264_idr(), 2, 1024, 100, 20);
    let mut events = Vec::new();
    for pkt in &f1 {
        rx.receive(pkt, 1_000_000, &mut events);
    }
    assert_eq!(frames(&events).len(), 1);
    rx.frame_decoded(FrameType::Idr);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, VideoEvent::Signal(VideoSignal::FecStatus(_)))),
        "clean GF(2^16) frame without loss must skip FecStatus: {events:?}"
    );

    // PEN-02: Clean gap frame 1 -> frame 3 must emit InvalidateFrames(2, 2) immediately on packet 0 of frame 3.
    events.clear();
    let f3 = gf16_test_frame(&mut seq, 3, &h264_p(2500), 5, 1024, 100, 25);
    rx.receive(&f3[0], 1_016_000, &mut events);
    assert!(
        events.iter().any(|e| matches!(
            e,
            VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 2, last: 2 })
        )),
        "clean GF(2^16) gap 1 -> 3 must emit InvalidateFrames immediately: {events:?}"
    );
    assert_eq!(rx.stats().newest_frame, 3, "the lost frame counts as sent");

    // Complete frame 3 via recovery with duplicate shard 0 (drop data shard 1, replay data shard 0, send parity).
    events.clear();
    rx.receive(&f3[0], 1_016_100, &mut events); // duplicate shard 0 must not inflate counts
    for pkt in &f3[2..] {
        rx.receive(pkt, 1_016_200, &mut events);
    }
    assert_eq!(frames(&events).len(), 1);
    let fec_status_pos = events
        .iter()
        .position(|e| matches!(e, VideoEvent::Signal(VideoSignal::FecStatus(_))))
        .expect("recovered GF(2^16) frame must emit FecStatus");
    let fec_block_pos = events
        .iter()
        .position(|e| matches!(e, VideoEvent::Signal(VideoSignal::FecBlock(_))))
        .expect("recovered GF(2^16) frame must emit FecBlock");
    assert!(
        fec_status_pos < fec_block_pos,
        "FecStatus must precede FecBlock on the wire"
    );
    let VideoEvent::Signal(VideoSignal::FecStatus(status)) = &events[fec_status_pos] else {
        unreachable!()
    };
    assert_eq!(status.frame_index, 3);
    assert_eq!(status.block_index, 0);
    assert_eq!(status.block_count, 1);
    assert!(status.received_data_packets < status.total_data_packets);
    assert!(
        u32::from(status.received_data_packets) + u32::from(status.received_parity_packets)
            >= u32::from(status.total_data_packets)
    );
    assert_eq!(status.fec_percentage, 25);

    // E2E-1 + PEN-01: Multi-block frame 4 loses unseen block 1, then receives a frame 5 packet that
    // advances `current_frame` to 5 before failing `finish_frame` (`last_payload_len > slice`) ->
    // must still emit unrecoverable FecStatus + FecBlock + InvalidateFrames for frame 4.
    events.clear();
    let f4 = gf16_test_frame(&mut seq, 4, &h264_p(2500), 1, 1024, 2, 20);
    // Send only 1 shard of block 0 (leave block 0 incomplete and block 1 unseen).
    rx.receive(&f4[0], 1_032_000, &mut events);
    let mut bad_f5 = f3[0].clone();
    bad_f5[20..24].copy_from_slice(&5u32.to_le_bytes());
    bad_f5
        [rubylight_protocol::fec_gf16::HEADER_OFFSET..rubylight_protocol::fec_gf16::PAYLOAD_OFFSET]
        .copy_from_slice(
            &rubylight_protocol::fec_gf16::BlockHeader {
                shard_index: 0,
                data_shards: 1,
                parity_shards: 0,
                block_index: 0,
                block_count: 1,
            }
            .encode(),
        );
    bad_f5[rubylight_protocol::fec_gf16::PAYLOAD_OFFSET + 4
        ..rubylight_protocol::fec_gf16::PAYLOAD_OFFSET + 6]
        .copy_from_slice(&(2048u16).to_le_bytes());
    rx.receive(&bad_f5, 1_048_000, &mut events);
    rx.expire_reorder(1_049_000, &mut events);
    let f4_status_pos = events
        .iter()
        .position(|e| {
            matches!(
                e,
                VideoEvent::Signal(VideoSignal::FecStatus(s)) if s.frame_index == 4
            )
        })
        .expect("unrecovered multi-block GF(2^16) frame must emit FecStatus");
    let f4_block_pos = events
        .iter()
        .position(|e| {
            matches!(
                e,
                VideoEvent::Signal(VideoSignal::FecBlock(b)) if b.frame == 4 && b.unrecovered
            )
        })
        .expect("unrecovered GF(2^16) frame must emit unrecovered FecBlock");
    assert!(f4_status_pos < f4_block_pos);
    let VideoEvent::Signal(VideoSignal::FecStatus(f4_status)) = &events[f4_status_pos] else {
        unreachable!()
    };
    assert!(
        u32::from(f4_status.received_data_packets) + u32::from(f4_status.received_parity_packets)
            < u32::from(f4_status.total_data_packets),
        "unrecovered frame must keep received < total_data even with unseen blocks: {f4_status:?}"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        VideoEvent::Signal(VideoSignal::InvalidateFrames { first: 4, last: 4 })
    )));

    // Oversized shard counts (> u16::MAX) clamp safely to u16::MAX.
    let clamped = VideoReceiver::build_gf16_fec_status(
        99, 80_000, 16_000, 79_500, 500, 0xffff, 16, 500, 1000, 500, 20, 500, false,
    );
    assert_eq!(clamped.total_data_packets, u16::MAX);
    assert!(clamped.received_data_packets < clamped.total_data_packets);
    assert!(
        u32::from(clamped.received_data_packets) + u32::from(clamped.received_parity_packets)
            >= u32::from(clamped.total_data_packets)
    );
}

#[test]
fn pyrowave_gf16_envelope_suppresses_early_chunks_and_decodes_cleanly() {
    use rubylight_protocol::pyrowave::Records;

    // Build a multi-chunk (>16 KiB) PyroWave bitstream with sequence header, two records, and a
    // PADDING record so `Records::push_frame` exercises multi-packet envelope parsing.
    let mut bitstream = Vec::new();
    let header_w0 = 0x8000_0000u32 | 63u32 | (63u32 << 14) | (1u32 << 28);
    let header_w1 = 2u32;
    bitstream.extend_from_slice(&header_w0.to_le_bytes());
    bitstream.extend_from_slice(&header_w1.to_le_bytes());

    let mut rec0 = vec![0u8; 9000];
    let r0_w0 = (1u32 << 28) | ((9000u32 / 4) << 16);
    rec0[..4].copy_from_slice(&r0_w0.to_le_bytes());
    rec0[4..8].copy_from_slice(&(0u32 << 8).to_le_bytes());
    rec0[8..].fill(0x3C);
    bitstream.extend_from_slice(&rec0);

    // PADDING record (16 bytes total: u32::MAX, word_count=2, 8 zero bytes).
    bitstream.extend_from_slice(&u32::MAX.to_le_bytes());
    bitstream.extend_from_slice(&2u32.to_le_bytes());
    bitstream.extend_from_slice(&[0u8; 8]);

    let mut rec1 = vec![0u8; 9500];
    let r1_w0 = (1u32 << 28) | ((9500u32 / 4) << 16);
    rec1[..4].copy_from_slice(&r1_w0.to_le_bytes());
    rec1[4..8].copy_from_slice(&(1u32 << 8).to_le_bytes());
    rec1[8..].fill(0x5A);
    bitstream.extend_from_slice(&rec1);

    let mut cfg = config(0x01_0000);
    cfg.packet_size = 1400;
    cfg.pyrowave_records = true;
    cfg.early_chunks = true;
    let mut rx = VideoReceiver::new(cfg);
    rx.enable_gf16();
    let mut seq = 1u16;
    let pkts = gf16_test_frame(&mut seq, 1, &bitstream, 2, 1024, 100, 20);
    let mut events = Vec::new();
    for pkt in &pkts {
        rx.receive(pkt, 50_000, &mut events);
    }

    assert!(
        !events.iter().any(|e| matches!(e, VideoEvent::Chunk { .. })),
        "GF(2^16) PyroWave must not flood Item::Chunk for an already-assembled frame"
    );
    let frames = frames(&events);
    assert_eq!(frames.len(), 1);
    assert_eq!(&frames[0].data()[..4], &[0, 0, 0, 0]);
    assert_eq!(frames[0].host_processing_latency, 7);

    let mut records = Records::with_geometry(64, 64, false);
    let mut pushed = Vec::new();
    assert!(records.push_frame(frames[0].data(), |slice| {
        pushed.push(slice.to_vec());
        true
    }));
    assert_eq!(records.loss_percent, 0.0);
    assert_eq!(pushed.len(), 3);
    assert_eq!(pushed[1], rec0);
    assert_eq!(pushed[2], rec1);
}

#[test]
fn encrypted_gf16_feedback_pre_drops_beyond_trailing_window_and_counts_unique_shards() {
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_protocol::fec_gf16::{
        BlockHeader, HEADER_OFFSET, MULTI_FEC_FLAG_GF16, MULTI_FEC_FLAGS_OFFSET, PAYLOAD_OFFSET,
    };

    let key = [19u8; 16];
    let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(&key));
    let encrypt = |mut pkt: Vec<u8>, n: u64, frame_num: u32| {
        let mut iv = [0u8; 12];
        iv[..8].copy_from_slice(&n.to_le_bytes());
        let tag = cipher
            .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], &mut pkt)
            .unwrap();
        let mut out = iv.to_vec();
        out.extend_from_slice(&frame_num.to_le_bytes());
        out.extend_from_slice(&tag);
        out.extend_from_slice(&pkt);
        out
    };

    let mut cfg = config(0x1000);
    cfg.encryption_key = Some(key);
    let mut rx = VideoReceiver::new(cfg);
    rx.enable_gf16();
    rx.enable_transport_feedback();

    let mut seq = 1u16;
    let f25 = gf16_test_frame(&mut seq, 25, &h264_idr(), 2, 64, 100, 50);
    assert!(f25.len() >= 3);
    let mut events = Vec::new();
    // Deliver data shards for frame 25, then a duplicate data shard and trailing parity shard.
    let data_count = usize::from(f25[0][HEADER_OFFSET + 2]);
    for (i, pkt) in f25.iter().take(data_count).enumerate() {
        rx.receive(&encrypt(pkt.clone(), i as u64, 25), 1_000, &mut events);
    }
    rx.receive(&encrypt(f25[0].clone(), 100, 25), 1_050, &mut events);
    rx.receive(
        &encrypt(f25[data_count].clone(), 101, 25),
        1_100,
        &mut events,
    );
    let fec_block = events
        .iter()
        .find_map(|e| match e {
            VideoEvent::Signal(VideoSignal::FecBlock(b)) if b.frame == 25 => Some(*b),
            _ => None,
        })
        .expect("FecBlock for frame 25");
    assert_eq!(fec_block.arrived_shards, data_count as u32);
    assert_eq!(fec_block.missing_shards, 0);

    // Tampered frame 5 (25 - 5 = 20 > ENCRYPTED_FEEDBACK_TRAILING_FRAMES = 16) must drop pre-AEAD.
    let mut stale = vec![0u8; PAYLOAD_OFFSET + 64];
    stale[0] = 0x90;
    stale[20..24].copy_from_slice(&5u32.to_le_bytes());
    stale[MULTI_FEC_FLAGS_OFFSET] = 0x10 | MULTI_FEC_FLAG_GF16;
    stale[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(
        &BlockHeader {
            shard_index: 0,
            data_shards: 1,
            parity_shards: 0,
            block_index: 0,
            block_count: 1,
        }
        .encode(),
    );
    let mut enc_stale = encrypt(stale.clone(), 200, 5);
    enc_stale[20] ^= 0xFF;
    rx.receive(&enc_stale, 2_000, &mut events);
    assert_eq!(
        rx.stats().decrypt_failures,
        0,
        "frame older than ENCRYPTED_FEEDBACK_TRAILING_FRAMES must drop before AEAD"
    );

    // Tampered frame 15 (25 - 15 = 10 <= 16) still enters AEAD so valid trailing feedback tallies.
    stale[20..24].copy_from_slice(&15u32.to_le_bytes());
    let mut enc_recent = encrypt(stale, 201, 15);
    enc_recent[20] ^= 0xFF;
    rx.receive(&enc_recent, 2_100, &mut events);
    assert_eq!(rx.stats().decrypt_failures, 1);
}

#[test]
fn lookahead_oldest_cache_matches_linear_min_across_reorders_and_wrap() {
    let mut rx = VideoReceiver::new(config(0x1000));
    rx.enable_gf16();
    let mut events = Vec::new();
    let mut idr = h264_idr();
    idr.resize(96, 0x5A);
    let p_frame = h264_p(96);

    // Advance depacketizer frame cursor near u32::MAX in two half-space IDR steps so
    // u32::MAX -> 0 -> 1 -> 2 tests true wraparound ordering in `lookahead`.
    let mut seq = 1u16;
    // Such steps take weeks at a picture rate the receiver believes.
    const WEEKS: u64 = 3_000_000_000_000;
    for (seed_no, at) in [(0x7000_0000u32, 1_000), (0xE000_0000u32, WEEKS / 3 * 2)] {
        for pkt in gf16_test_frame(&mut seq, seed_no, &idr, 2, 64, 100, 0) {
            rx.receive(&pkt, at, &mut events);
        }
    }
    events.clear();

    // Hold frame u32::MAX open (deliver only shard 0 of 2) so subsequent frames enter lookahead
    // across the u32::MAX -> 0 -> 1 -> 2 wraparound boundary. Make frame 1 an IDR so it
    // completes cleanly even though incomplete frame 0 expires.
    let f_max = gf16_test_frame(&mut seq, u32::MAX, &idr, 2, 64, 100, 0);
    let f_0 = gf16_test_frame(&mut seq, 0, &p_frame, 1, 64, 100, 0);
    let f_1 = gf16_test_frame(&mut seq, 1, &idr, 2, 64, 100, 0);
    let f_2 = gf16_test_frame(&mut seq, 2, &p_frame, 1, 64, 100, 0);
    assert!(f_max.len() >= 2 && f_0.len() >= 2 && f_1.len() >= 2 && f_2.len() >= 2);

    rx.receive(&f_max[0], WEEKS + 10_000, &mut events);
    assert!(rx.lookahead.is_empty());

    // Arrive out-of-order: frame 2 at 10_200, frame 0 at 10_150 (inserted before 2, lowers min),
    // frame 1 at 10_300 (inserted between 0 and 2, keeps min), second shard of frame 1 at 10_100
    // (lowers min again without being at the front of lookahead!).
    rx.receive(&f_2[0], WEEKS + 10_200, &mut events);
    assert_eq!(rx.reorder_deadline_us(), Some(WEEKS + 10_200 + REORDER_GRACE_US));
    rx.receive(&f_0[0], WEEKS + 10_150, &mut events);
    assert!(!rx.lookahead_by_time);
    assert_eq!(rx.lookahead_oldest, Some(WEEKS + 10_150));
    assert_eq!(rx.reorder_deadline_us(), Some(WEEKS + 10_150 + REORDER_GRACE_US));
    rx.receive(&f_1[0], WEEKS + 10_300, &mut events);
    assert_eq!(rx.lookahead_oldest, Some(WEEKS + 10_150));
    rx.receive(&f_1[1], WEEKS + 10_100, &mut events);
    assert_eq!(rx.lookahead_oldest, Some(WEEKS + 10_100));
    assert_eq!(rx.reorder_deadline_us(), Some(WEEKS + 10_100 + REORDER_GRACE_US));
    assert_eq!(rx.lookahead.len(), 4);

    // Before 10_100 + REORDER_GRACE_US, lookahead must stay held.
    rx.expire_reorder(WEEKS + 10_100 + REORDER_GRACE_US - 1, &mut events);
    assert_eq!(rx.lookahead.len(), 4);

    // Completing frame u32::MAX drains frame 0 (front, ts=10_150 > min 10_100, so cached min
    // stays 10_100) and then holds frame 1 until its own completion or grace expiry.
    rx.receive(&f_max[1], WEEKS + 10_400, &mut events);
    assert!(frames(&events).iter().any(|f| f.number == u32::MAX));
    // Now expire grace at 10_100 + REORDER_GRACE_US: remaining lookahead drains cleanly.
    rx.expire_reorder(WEEKS + 10_100 + REORDER_GRACE_US, &mut events);
    assert!(rx.lookahead.is_empty());
    assert!(rx.lookahead_by_time);
    assert_eq!(rx.lookahead_oldest, None);
    assert!(
        frames(&events).iter().any(|f| f.number == 1),
        "frame 1 (both shards held in lookahead) must complete after reorder drain"
    );
}

mod capture_timing;
mod damaged_records;
mod dolby_vision;
pub(crate) mod early_chunks;
mod multi_block;
mod number_jumps;
mod sei;
mod slice_delivery;
mod split_headers;
mod still_picture;
