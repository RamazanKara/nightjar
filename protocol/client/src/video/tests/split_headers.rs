//! Parameter sets that run over a packet's edge, as Intel's encoder writes them with one PPS for
//! each of its quantization matrices: put together again, with the key slice behind them found.

use super::*;
use crate::fec_gf16::Gf16Frame;
use proptest::collection::vec;
use proptest::prelude::*;

const HEVC: u32 = 0x100;
const H264: u32 = 0x1;

/// An Annex B unit of `len` bytes, its start code included.
fn unit(out: &mut Vec<u8>, header: &[u8], len: usize) {
    let end = out.len() + len;
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(header);
    let body = end - out.len();
    out.extend((0..body as u32).map(|i| (i % 247) as u8 | 1));
}

/// The first picture of an Arc B580: a VPS, an SPS with matrices, a small PPS, four with matrices
/// and the key slice at 1,476. The first packet had 1,360 bytes of it.
fn arc_picture() -> Vec<u8> {
    let mut bytes = Vec::new();
    unit(&mut bytes, &[0x40, 0x01], 37);
    unit(&mut bytes, &[0x42, 0x01], 252);
    for (id, len) in [11, 299, 296, 292, 289].into_iter().enumerate() {
        unit(&mut bytes, &[0x44, 0x01, 0xc1 + id as u8], len);
    }
    assert_eq!(bytes.len(), 1476);
    unit(&mut bytes, &[0x26, 0x01], 731);
    bytes
}

/// The same in H.264, with SEI before, between and after the parameter sets.
fn h264_picture() -> Vec<u8> {
    let mut bytes = Vec::new();
    unit(&mut bytes, &[0x09, 0xf0], 6);
    unit(&mut bytes, &[0x06, 0x05], 20);
    unit(&mut bytes, &[0x67, 0x64], 40);
    for id in 0..5 {
        unit(&mut bytes, &[0x68, 0xc1 + id], 130);
        unit(&mut bytes, &[0x06, 0x05], 30);
    }
    unit(&mut bytes, &[0x65], 700);
    bytes
}

fn hevc_with_sei() -> Vec<u8> {
    let mut bytes = Vec::new();
    unit(&mut bytes, &[0x46, 0x01, 0x50], 7);
    unit(&mut bytes, &[0x4e, 0x01], 20);
    unit(&mut bytes, &[0x40, 0x01], 37);
    unit(&mut bytes, &[0x4e, 0x01], 80);
    unit(&mut bytes, &[0x42, 0x01], 252);
    for id in 0..5 {
        unit(&mut bytes, &[0x44, 0x01, 0xc1 + id], 299);
        unit(&mut bytes, &[0x4e, 0x01], 60);
    }
    unit(&mut bytes, &[0x26, 0x01], 700);
    bytes
}

/// What a decoder gets: each parameter set on its own, then the picture in one piece.
fn decoder_input(frame: &Frame, len: usize) -> (Vec<(BufferType, Vec<u8>)>, Vec<u8>) {
    let mut sets = Vec::new();
    let mut picture = Vec::new();
    for (kind, bytes) in frame.buffer_slices() {
        if kind == BufferType::PicData {
            picture.extend_from_slice(bytes);
        } else {
            assert!(picture.is_empty(), "a parameter set behind the picture");
            sets.push((kind, bytes.to_vec()));
        }
    }
    let set_bytes: usize = sets.iter().map(|(_, bytes)| bytes.len()).sum();
    // The last packet's zero padding.
    assert!(picture[len - set_bytes..].iter().all(|&byte| byte == 0));
    picture.truncate(len - set_bytes);
    (sets, picture)
}

/// The frame as it comes in one piece, without packets.
fn whole(format: u32, payload: &[u8]) -> Vec<VideoEvent> {
    let config = config(format);
    let mut depacketizer = Depacketizer::new(&config);
    let mut pools = Pools {
        packet_size: config.packet_size,
        packets: Vec::new(),
        frames: Vec::new(),
    };
    let mut stats = VideoStats::default();
    let mut events = Vec::new();
    let mut frame = Gf16Frame {
        frame_index: 1,
        frame_type: 2,
        host_latency: 0,
        capture_start_host_us: 0,
        data: payload.to_vec(),
        recovered: 0,
    };
    let mut io = Io {
        sink: &mut events,
        pools: &mut pools,
        stats: &mut stats,
        now_us: 1_000_000,
    };
    depacketizer.process_gf16_frame_with_envelope(&mut frame, 0, 1_000_000, 0, false, &mut io);
    events
}

fn receiver(format: u32, packet_size: usize) -> (Host, VideoReceiver) {
    let receiver = VideoReceiver::new(VideoConfig {
        packet_size,
        ..config(format)
    });
    (Host::with_packet_size(packet_size), receiver)
}

#[test]
fn an_arc_cards_first_hevc_picture_is_shown() {
    let bytes = arc_picture();
    // 1,360 bytes behind the packet's and the frame's header.
    let (mut host, mut rx) = receiver(HEVC, 1360 + 24);
    let mut events = Vec::new();
    for packet in host.frame(&bytes, 2) {
        rx.receive(&packet, 1_000_000, &mut events);
    }
    let decoded = frames(&events);
    assert_eq!(decoded.len(), 1);
    assert_eq!(rx.first_skipped(), None);
    assert_eq!(decoded[0].frame_type, FrameType::Idr);
    let (sets, picture) = decoder_input(decoded[0], bytes.len());
    let lengths: Vec<_> = sets.iter().map(|(kind, set)| (*kind, set.len())).collect();
    use BufferType::{Pps, Sps, Vps};
    assert_eq!(
        lengths,
        [
            (Vps, 37),
            (Sps, 252),
            (Pps, 11),
            (Pps, 299),
            (Pps, 296),
            (Pps, 292),
            (Pps, 289)
        ]
    );
    assert_eq!(picture, bytes[1476..]);
}

/// Whatever the packets' size, so with an edge at every byte: inside a parameter set, exactly
/// between two, inside a start code, and with headers over many packets.
#[test]
fn a_packets_edge_anywhere_in_the_headers_changes_nothing() {
    for (format, bytes) in [
        (HEVC, arc_picture()),
        (HEVC, hevc_with_sei()),
        (H264, h264_picture()),
    ] {
        let events = whole(format, &bytes);
        let one_piece = frames(&events);
        assert_eq!(one_piece.len(), 1);
        // An access unit delimiter is not for the decoder.
        let len = one_piece[0].data().len();
        let expected = decoder_input(one_piece[0], len);
        assert!(expected.0.len() >= 6);
        for first in 64..bytes.len() {
            let (mut host, mut rx) = receiver(format, first + 24);
            let mut events = Vec::new();
            for packet in host.frame(&bytes, 2) {
                rx.receive(&packet, 1_000_000, &mut events);
            }
            let decoded = frames(&events);
            assert_eq!(decoded.len(), 1, "format {format}, edge at {first}");
            assert_eq!(decoded[0].frame_type, FrameType::Idr);
            assert_eq!(
                decoder_input(decoded[0], len),
                expected,
                "format {format}, edge at {first}"
            );
        }
    }
}

#[test]
fn headers_that_miss_a_packet_are_not_a_picture_and_the_next_ones_are() {
    let bytes = arc_picture();
    let (mut host, mut rx) = receiver(HEVC, 500);
    let mut events = Vec::new();
    // Five packets of headers and picture, one for repairs: two gone are one too many.
    for (index, packet) in host.frame(&bytes, 2).iter().enumerate() {
        if index != 1 && index != 2 {
            rx.receive(packet, 1_000_000, &mut events);
        }
    }
    assert!(frames(&events).is_empty());
    for packet in host.frame(&bytes, 2) {
        rx.receive(&packet, 2_000_000, &mut events);
    }
    // The next picture waits until the missing packets had their time to come.
    rx.expire_reorder(2_100_000, &mut events);
    let decoded = frames(&events);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].number, 2);
    assert_eq!(decoder_input(decoded[0], bytes.len()).0.len(), 7);
}

/// The parameter sets alone don't make a picture that can be joined at.
#[test]
fn split_headers_before_an_inter_slice_are_no_key_frame() {
    let mut bytes = arc_picture();
    bytes[1480] = 0x02;
    let (mut host, mut rx) = receiver(HEVC, 1360 + 24);
    let mut events = Vec::new();
    for packet in host.frame(&bytes, 2) {
        rx.receive(&packet, 1_000_000, &mut events);
    }
    assert!(frames(&events).is_empty());
    assert_eq!(rx.first_skipped(), Some(1));
}

/// Intel's H.264 encoder repeats its PPS with each picture, all of them if it has several.
#[test]
fn a_later_picture_goes_without_all_its_repeated_parameter_sets() {
    for (format, parameters, slice) in [
        (H264, &[0x68, 0xce][..], &[0x41][..]),
        (HEVC, &[0x44, 0x01][..], &[0x02, 0x01][..]),
    ] {
        let first = if format == H264 {
            h264_picture()
        } else {
            arc_picture()
        };
        let mut later = Vec::new();
        for _ in 0..5 {
            unit(&mut later, parameters, 60);
        }
        let start = later.len();
        unit(&mut later, slice, 2000);
        let (mut host, mut rx) = receiver(format, 1392);
        let mut events = Vec::new();
        for (payload, kind) in [(&first, 2), (&later, 1)] {
            for packet in host.frame(payload, kind) {
                rx.receive(&packet, 1_000_000, &mut events);
            }
        }
        let decoded = frames(&events);
        assert_eq!(decoded.len(), 2, "format {format}");
        assert_eq!(decoded[1].frame_type, FrameType::P);
        let (sets, picture) = decoder_input(decoded[1], later.len() - start);
        assert!(sets.is_empty());
        assert_eq!(picture, later[start..]);
    }
}

/// Every decoder input in `events`.
fn decoder_inputs(events: &[VideoEvent]) -> Vec<Vec<(BufferType, Vec<u8>)>> {
    let mut inputs = Vec::new();
    for frame in frames(events) {
        let mut input: Vec<(BufferType, Vec<u8>)> = Vec::new();
        for (kind, bytes) in frame.buffer_slices() {
            match input.last_mut() {
                Some((BufferType::PicData, picture)) if kind == BufferType::PicData => {
                    picture.extend_from_slice(bytes);
                }
                _ => input.push((kind, bytes.to_vec())),
            }
        }
        // The last packet's zero padding.
        if let Some((_, last)) = input.last_mut() {
            last.truncate(
                last.iter()
                    .rposition(|&byte| byte != 0)
                    .map_or(0, |i| i + 1),
            );
        }
        inputs.push(input);
    }
    inputs
}

fn in_packets(format: u32, payload: &[u8], first: usize) -> Vec<VideoEvent> {
    let (mut host, mut rx) = receiver(format, first + 24);
    let mut events = Vec::new();
    for packet in host.frame(payload, 2) {
        rx.receive(&packet, 1_000_000, &mut events);
    }
    events
}

proptest! {
    #[test]
    fn fuzz_headers_in_packets_are_those_in_one_piece(
        hevc in any::<bool>(),
        units in vec((0usize..5, 8usize..400), 0..12),
        key in any::<bool>(),
        slices in vec(8usize..900, 1..4),
        first in 48usize..1500,
    ) {
        let format = if hevc { HEVC } else { H264 };
        let headers: [&[u8]; 5] = if hevc {
            [&[0x40, 0x01], &[0x42, 0x01], &[0x44, 0x01], &[0x4e, 0x01], &[0x46, 0x01]]
        } else {
            [&[0x67], &[0x67], &[0x68], &[0x06], &[0x09]]
        };
        let slice: &[u8] = match (hevc, key) {
            (true, true) => &[0x26, 0x01],
            (true, false) => &[0x02, 0x01],
            (false, true) => &[0x65],
            (false, false) => &[0x41],
        };
        let mut bytes = Vec::new();
        unit(&mut bytes, headers[0], 30);
        for (kind, len) in units {
            unit(&mut bytes, headers[kind], len);
        }
        for len in slices {
            unit(&mut bytes, slice, len);
        }
        let expected = decoder_inputs(&whole(format, &bytes));
        prop_assert_eq!(expected.len(), usize::from(key));
        prop_assert_eq!(decoder_inputs(&in_packets(format, &bytes, first)), expected);
    }

    #[test]
    fn fuzz_damaged_headers_never_panic(
        bytes in prop_oneof![
            crate::fuzz_tests::mutated(arc_picture()),
            crate::fuzz_tests::mutated(hevc_with_sei()),
            crate::fuzz_tests::mutated(h264_picture()),
        ],
        hevc in any::<bool>(),
        first in 48usize..1500,
    ) {
        let format = if hevc { HEVC } else { H264 };
        whole(format, &bytes);
        in_packets(format, &bytes, first);
    }
}
