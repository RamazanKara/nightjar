//! Unit tests for the CPU PyroWave decoder, early CPU and GPU chunks, and dump helpers.

use std::time::Instant;

use rubylight_protocol::pyrowave::push_container;

use super::*;

#[cfg(any(windows, target_os = "linux"))]
#[path = "gpu_tests_common.rs"]
pub(super) mod gpu_common;

#[test]
fn gpu_chunks_push_in_arrival_order_then_only_the_header_and_missing_blocks() {
    let _ = nightjar_core::session::now_us();
    let (container, width, height, full) = fixture(0);
    let bits = bitstream(container);
    let mut packets = host_packets(&bits);
    packets.swap(2, 3); // Push out of index order, even though finish sorts the cache.
    let mut records = Records::with_geometry(width as u32, height as u32, full);
    for lost in [&[][..], &[1][..], &[][..]] {
        records.begin_frame();
        let mut first_block_us = 0;
        for (i, (flags, payload)) in arrived(&packets, lost).into_iter().enumerate() {
            let before = first_block_us;
            let mut pushed = Vec::new();
            let state = gpu::push_chunk(
                &mut records,
                flags,
                &payload,
                &mut first_block_us,
                |block| {
                    pushed.extend_from_slice(block);
                    true
                },
            );
            assert!(state == Early::Active);
            assert_eq!(pushed, &payload[if i == 0 { 16 } else { 0 }..]);
            assert!(first_block_us > 0);
            if before != 0 {
                assert_eq!(first_block_us, before);
            }
        }
        let mut tail = Vec::new();
        assert!(records.finish_after_drain(|packet| {
            tail.extend_from_slice(packet);
            true
        }));
        let mut expected = bits[..8].to_vec();
        for index in lost {
            expected.extend_from_slice(&packets[*index].1);
        }
        assert_eq!(tail, expected);
    }
}

#[test]
fn gpu_chunks_without_an_accepted_block_have_no_first_block_time() {
    use rubylight_protocol::pyrowave::PACKET_CONTIGUOUS;

    let _ = nightjar_core::session::now_us();
    let (flags, payload) = &host_packets(&bitstream(fixture(0).0))[0];
    let mut records = Records::default();
    for accept in [0, 1] {
        records.begin_frame();
        let mut first_block_us = 0;
        let state = gpu::push_chunk(
            &mut records,
            *flags,
            &payload[..16],
            &mut first_block_us,
            |_| panic!("a sequence header alone has no early blocks"),
        );
        assert!(state == Early::Active);
        assert_eq!(first_block_us, 0);
        let mut attempts = 0;
        let state = gpu::push_chunk(
            &mut records,
            PACKET_CONTIGUOUS,
            &payload[16..],
            &mut first_block_us,
            |_| {
                attempts += 1;
                attempts <= accept
            },
        );
        assert!(state == Early::Failed);
        assert_eq!(attempts, accept + 1, "stop at the first refused block");
        assert_eq!(first_block_us > 0, accept > 0);
    }
}

#[test]
fn a_linux_decode_splits_at_the_submit_when_it_is_known() {
    let start = Instant::now();
    let later = start + std::time::Duration::from_millis(3);
    assert_eq!(
        submit_split(start, Some(later)),
        later,
        "submit up to there, the GPU after"
    );
    assert_eq!(
        submit_split(start, None),
        start,
        "unknown: the whole call is the GPU wait"
    );
    assert_eq!(
        submit_split(later, Some(start)),
        later,
        "a mark from an earlier decode is not this one's"
    );
}

#[test]
fn half_storage_rounds_ties_to_even() {
    for (value, bits) in [
        (0.0, 0),
        (-0.0, 0x8000),
        (1.0, 0x3c00),
        (-2.0, 0xc000),
        (65504.0, 0x7bff),
        (2.0f32.powi(-24), 1),
        (2.0f32.powi(-14), 0x0400),
        (1.0 + 2.0f32.powi(-11), 0x3c00),
    ] {
        assert_eq!(half(value), bits);
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("f16c") {
        let values: Vec<_> = (-32768..32768).map(|i| i as f32 / 32768.0).collect();
        let mut row = vec![[0; 4]; values.len()];
        unsafe {
            pack_half_row(&mut row, [&values; 3]);
        }
        for (pixel, value) in row.iter().zip(values) {
            assert_eq!(*pixel, [half(value), half(value), half(value), 0x3c00]);
        }
    }
}

#[test]
fn bitplane_rows_match_independent_lane_decoding_including_partial_bytes() {
    // A row carries a base depth of 0..15 plus 0..3 additional bitplanes.
    for bits in 0..=18 {
        for seed in 0..=255u8 {
            let planes: Vec<_> = (0..bits)
                .map(|i| seed.rotate_left(i) ^ (i * 13) as u8)
                .collect();
            let expected: [u32; 8] = std::array::from_fn(|i| {
                planes
                    .iter()
                    .fold(0, |v, byte| (v << 1) | u32::from((byte >> i) & 1))
            });
            let mut actual = [u32::MAX; 8];
            cpu::unpack_row(&planes, &mut actual);
            assert_eq!(actual, expected);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
#[test]
fn metal_coefficients_use_the_padded_chroma_quadrant() {
    for full in [false, true] {
        let mut decoder = Decoder::new(162, 130, full).unwrap();
        for (plane, value) in decoder.planes.iter_mut().zip([0.25, -0.5, 0.75]) {
            // Poison even the unused chroma to catch reads beyond the active bands.
            plane.fill(value);
        }
        let frame = decoder.coefficient_frame().unwrap();
        let info = frame.info();
        for y in 0..decoder.rows {
            // SAFETY: The live frame owns a complete padded RGBA16F row at this pitch.
            let row = unsafe {
                std::slice::from_raw_parts(
                    info.data[0]
                        .add(y * info.linesize[0] as usize)
                        .cast::<[u16; 4]>(),
                    decoder.stride,
                )
            };
            for (x, pixel) in row.iter().enumerate() {
                let chroma = full || (x < decoder.stride / 2 && y < decoder.rows / 2);
                let expected = if chroma {
                    [half(0.25), half(-0.5), half(0.75), half(1.0)]
                } else {
                    [half(0.25), 0, 0, half(1.0)]
                };
                assert_eq!(*pixel, expected, "full={full} at {x},{y}");
            }
        }
    }
}

#[test]
fn packing_distinct_channels_preserves_order_and_short_tails() {
    #[cfg(target_arch = "x86_64")]
    let fast = std::is_x86_feature_detected!("f16c");
    #[cfg(not(target_arch = "x86_64"))]
    let fast = false;
    let values: Vec<_> = (-32..32).map(|i| i as f32 * 0.125).collect();
    for width in 0..=31 {
        let mut row = vec![[0xffff; 4]; width + 1];
        pack::pack_row(
            &mut row[..width],
            [&values, &values[16..], &values[32..]],
            fast,
        );
        for (x, pixel) in row[..width].iter().enumerate() {
            assert_eq!(
                *pixel,
                [
                    half(values[x]),
                    half(values[x + 16]),
                    half(values[x + 32]),
                    0x3c00
                ]
            );
        }
        assert_eq!(row[width], [0xffff; 4]);
    }
}

#[test]
fn reference_codec_matches_all_chroma_and_bit_depths() {
    // Generated by a0d2e71's encoder and Vulkan decoder (FP32 storage) from
    // ramps with sharp edges; odd 4:4:4 dimensions also exercise band padding.
    let fixtures: [(&[u8], &[u8], bool, bool); 4] = [
        (
            include_bytes!("../../../tests/fixtures/pyrowave-420-8.bin"),
            include_bytes!("../../../tests/fixtures/pyrowave-420-8.yuv"),
            false,
            false,
        ),
        (
            include_bytes!("../../../tests/fixtures/pyrowave-444-8.bin"),
            include_bytes!("../../../tests/fixtures/pyrowave-444-8.yuv"),
            true,
            false,
        ),
        (
            include_bytes!("../../../tests/fixtures/pyrowave-420-10.bin"),
            include_bytes!("../../../tests/fixtures/pyrowave-420-10.yuv"),
            false,
            true,
        ),
        (
            include_bytes!("../../../tests/fixtures/pyrowave-444-10.bin"),
            include_bytes!("../../../tests/fixtures/pyrowave-444-10.yuv"),
            true,
            true,
        ),
    ];
    for (data, golden, full, ten) in fixtures {
        let (width, height) = if full { (131, 97) } else { (132, 98) };
        let mut decoder = Decoder::new(width, height, full).unwrap();
        decoder.decode(data).unwrap();
        let mut offset = 0;
        let max = if ten { 1023.0 } else { 255.0 };
        let mut error = 0.0f32;
        for p in 0..3 {
            let shift = usize::from(p != 0 && !full);
            for y in 0..height >> shift {
                for x in 0..width >> shift {
                    let expected = if ten {
                        let v = u16::from_le_bytes([golden[offset], golden[offset + 1]]);
                        offset += 2;
                        v
                    } else {
                        let v = u16::from(golden[offset]);
                        offset += 1;
                        v
                    };
                    let actual = decoder.sample(p, x << shift, y << shift) * max;
                    error = error.max((actual - f32::from(expected)).abs());
                }
            }
        }
        assert!(
            error < 1.1,
            "444={full}, 10-bit={ten}, maximum error={error} code values"
        );
        assert_eq!(offset, golden.len());
    }
}

#[test]
fn empty_frame_is_neutral_and_changed_geometry_is_rejected() {
    let mut decoder = Decoder::new(128, 128, true).unwrap();
    let mut frame = vec![1, 0, 0, 0, 8, 0, 0, 0];
    frame.extend_from_slice(&(0x8000_0000u32 | 127 | (127 << 14)).to_le_bytes());
    frame.extend_from_slice(&(1u32 << 26).to_le_bytes());
    decoder.decode(&frame).unwrap();
    for plane in 0..3 {
        assert_eq!(decoder.sample(plane, 127, 127), 0.5);
    }
    frame[8] = 126;
    assert!(decoder.decode(&frame).is_err());
    assert!(Decoder::new(16384, 16384, false).is_err());
}

#[test]
fn sparse_frames_clear_clipped_blocks_after_errors_and_reconnects() {
    for full in [false, true] {
        let mut decoder = Decoder::new(320, 224, full).unwrap();
        let mut empty = vec![1, 0, 0, 0, 8, 0, 0, 0];
        empty.extend_from_slice(&(0x8000_0000u32 | 319 | (223 << 14)).to_le_bytes());
        empty.extend_from_slice(&(u32::from(full) << 26).to_le_bytes());
        let mut record = vec![1, 0, 6, 0, 128, 0, 0, 0, 0x55, 0x55, 0x60];
        record.extend_from_slice(&[1; 8]);
        record.push(0b10101010);
        record.resize(24, 0);
        // The last block sits against a clipped edge in the chroma band.
        for index in [0, decoder.seen.len() - 1] {
            let mut frame = empty.clone();
            frame[4] += 24;
            frame[12] = 1;
            record[5..8].copy_from_slice(&(index as u32).to_le_bytes()[..3]);
            frame.extend_from_slice(&record);
            decoder.coefficients(&frame).unwrap();
            assert!(decoder.planes.iter().flatten().any(|&v| v != 0.0));
            decoder.coefficients(&empty).unwrap();
            assert!(decoder.planes.iter().flatten().all(|&v| v == 0.0));

            // A second, truncated record fails after the first block was written.
            frame[4] += 8;
            frame[12] = 2;
            frame.extend_from_slice(&[0xff, 0xff, 2, 0, 128, 1, 0, 0]);
            assert!(decoder.coefficients(&frame).is_err());
            assert!(decoder.planes.iter().flatten().any(|&v| v != 0.0));
            decoder.flush();
            assert!(decoder.planes.iter().flatten().all(|&v| v == 0.0));
            assert!(decoder.seen.iter().all(|&seen| !seen));
        }
    }
}

#[test]
fn coefficient_signs_swizzle_and_truncation() {
    let mut block = vec![1, 0, 6, 0, 128, 0, 0, 0, 0x55, 0x55, 0x60];
    block.extend_from_slice(&[1; 8]);
    block.push(0b10101010);
    block.resize(24, 0);
    let mut out = [0.0; 1024];
    let mut magnitudes = [0u32; 1024];
    decode_block(&block, &mut out, 32, (32, 32), &mut magnitudes).unwrap();
    assert!(out[0] > 0.0 && out[64] < 0.0 && out[128] > 0.0 && out[192] < 0.0);
    assert_eq!(out.iter().filter(|v| **v != 0.0).count(), 8);
    assert!(decode_block(&block[..19], &mut out, 32, (32, 32), &mut magnitudes).is_err());
}

#[test]
fn reused_magnitude_scratch_does_not_leak_into_an_empty_block_marker() {
    // First record fills block 0's magnitudes; the second record has an active ballot
    // entry with an all-zero control word (empty 8x8 block marker), which must decode
    // to zero coefficients even with the same dirty scratch.
    let mut filled = vec![1, 0, 6, 0, 128, 0, 0, 0, 0x55, 0x55, 0x60];
    filled.extend_from_slice(&[1; 8]);
    filled.push(0b10101010);
    filled.resize(24, 0);
    let mut empty = vec![1, 0, 6, 0, 128, 0, 0, 0, 0, 0, 0x60];
    empty.resize(12, 0);
    let mut scratch = [0u32; 1024];
    let mut first = [0.0; 1024];
    decode_block(&filled, &mut first, 32, (32, 32), &mut scratch).unwrap();
    assert!(first.iter().any(|v| *v != 0.0));
    let mut second = [0.0; 1024];
    decode_block(&empty, &mut second, 32, (32, 32), &mut scratch).unwrap();
    assert!(
        second.iter().all(|v| *v == 0.0),
        "empty block marker left stale values"
    );
}

/// The legacy container of a fixture as one bitstream: the sequence header, then blocks.
pub(super) fn bitstream(container: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    assert!(push_container(container, |packet| {
        out.extend_from_slice(packet);
        true
    }));
    out
}

/// The fixture's blocks packed whole into 1400-byte host packets, as (flags, payload).
pub(super) fn host_packets(bitstream: &[u8]) -> Vec<(u32, Vec<u8>)> {
    use rubylight_protocol::pyrowave::{PACKET_FRAME_END, PACKET_FRAME_START, PACKET_RECORD_START};
    let mut payloads: Vec<Vec<u8>> = vec![Vec::new()];
    let mut at = 8;
    while at < bitstream.len() {
        let length = ((word(bitstream, at) >> 16) & 0xfff) as usize * 4;
        let limit = if payloads.len() == 1 { 1400 - 16 } else { 1400 };
        assert!(
            length <= limit,
            "the fixture has a record larger than a packet"
        );
        if payloads.last().unwrap().len() + length > limit {
            payloads.push(Vec::new());
        }
        payloads
            .last_mut()
            .unwrap()
            .extend_from_slice(&bitstream[at..at + length]);
        at += length;
    }
    let last = payloads.last().unwrap().len() + if payloads.len() == 1 { 16 } else { 0 };
    let mut first = vec![1, 0, 0, 0, last as u8, (last >> 8) as u8, 0, 0];
    first.extend_from_slice(&bitstream[..8]);
    first.extend_from_slice(&payloads[0]);
    payloads[0] = first;
    let count = payloads.len();
    payloads
        .into_iter()
        .enumerate()
        .map(|(i, payload)| {
            let mut flags = PACKET_RECORD_START;
            if i == 0 {
                flags |= PACKET_FRAME_START;
            }
            if i == count - 1 {
                flags |= PACKET_FRAME_END;
            }
            (flags, payload)
        })
        .collect()
}

/// The packets that arrived, in order, the one after a gap not contiguous.
pub(super) fn arrived(packets: &[(u32, Vec<u8>)], lost: &[usize]) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut previous = None;
    for (i, (flags, payload)) in packets.iter().enumerate() {
        if lost.contains(&i) {
            continue;
        }
        let contiguous = if previous == Some(i.wrapping_sub(1)) {
            rubylight_protocol::pyrowave::PACKET_CONTIGUOUS
        } else {
            0
        };
        out.push((flags | contiguous, payload.clone()));
        previous = Some(i);
    }
    out
}

/// The client's frame data for those packets.
pub(super) fn envelope(packets: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 4];
    for (flags, payload) in packets {
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// Decodes each frame whole and chunk by chunk: the same planes and loss, frame after frame.
fn decode_both(
    width: usize,
    height: usize,
    full: bool,
    frames: &[Vec<(u32, Vec<u8>)>],
) -> (Decoder, Decoder) {
    let mut whole = Decoder::new(width, height, full).unwrap();
    let mut early = Decoder::new(width, height, full).unwrap();
    for packets in frames {
        let data = envelope(packets);
        whole.coefficients(&data).unwrap();
        for (i, (flags, payload)) in packets.iter().enumerate() {
            early.chunk(i == 0, *flags, payload);
        }
        early.coefficients(&data).unwrap();
        assert_eq!(early.source, Source::Early);
        assert_eq!(whole.source, Source::Frame);
        assert!(
            early.first_block_us > 0 && whole.first_block_us == 0,
            "only an early frame has a first-block time"
        );
        assert!(early.planes == whole.planes, "the planes differ");
        assert_eq!(early.loss_percent, whole.loss_percent);
    }
    (whole, early)
}

pub(super) fn fixture(which: usize) -> (&'static [u8], usize, usize, bool) {
    match which {
        0 => (
            include_bytes!("../../../tests/fixtures/pyrowave-420-8.bin"),
            132,
            98,
            false,
        ),
        1 => (
            include_bytes!("../../../tests/fixtures/pyrowave-420-10.bin"),
            132,
            98,
            false,
        ),
        2 => (
            include_bytes!("../../../tests/fixtures/pyrowave-444-8.bin"),
            131,
            97,
            true,
        ),
        _ => (
            include_bytes!("../../../tests/fixtures/pyrowave-444-10.bin"),
            131,
            97,
            true,
        ),
    }
}

#[test]
fn early_chunks_decode_exactly_like_the_whole_frame() {
    for which in 0..4 {
        let (container, width, height, full) = fixture(which);
        let bits = bitstream(container);
        let packets = host_packets(&bits);
        assert!(packets.len() >= 2, "the fixture spans packets");
        let records = (word(&bits, 4) & 0xff_ffff) as usize;
        let (whole, early) = decode_both(width, height, full, &[arrived(&packets, &[])]);
        assert_eq!(
            early.early_blocks, records,
            "every block was decoded before the frame completed"
        );
        // The envelope path agrees with the legacy container of the same blocks.
        let mut legacy = Decoder::new(width, height, full).unwrap();
        legacy.coefficients(container).unwrap();
        assert!(
            legacy.planes == whole.planes,
            "the envelope and the legacy container differ"
        );
        early.coefficient_frame().unwrap();
    }
}

/// The fixture's records cut into packets of `piece` bytes wherever the cut falls, so a
/// record runs over several packets: only the first has RECORD_START, the others continue it.
pub(super) fn spanning_packets(bitstream: &[u8], piece: usize) -> Vec<(u32, Vec<u8>)> {
    use rubylight_protocol::pyrowave::{
        PACKET_CONTIGUOUS, PACKET_FRAME_END, PACKET_FRAME_START, PACKET_RECORD_START,
    };
    let pieces: Vec<&[u8]> = bitstream[8..].chunks(piece).collect();
    let count = pieces.len();
    let last = pieces[count - 1].len() + if count == 1 { 16 } else { 0 };
    let mut prefix = vec![1, 0, 0, 0, last as u8, (last >> 8) as u8, 0, 0];
    prefix.extend_from_slice(&bitstream[..8]);
    pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            let mut flags = if i == 0 {
                PACKET_FRAME_START | PACKET_RECORD_START
            } else {
                PACKET_CONTIGUOUS
            };
            if i == count - 1 {
                flags |= PACKET_FRAME_END;
            }
            let mut payload = if i == 0 { prefix.clone() } else { Vec::new() };
            payload.extend_from_slice(piece);
            (flags, payload)
        })
        .collect()
}

#[test]
fn records_spanning_packets_decode_early_like_the_whole_frame() {
    for which in 0..4 {
        let (container, width, height, full) = fixture(which);
        let bits = bitstream(container);
        let records = (word(&bits, 4) & 0xff_ffff) as usize;
        for piece in [97, 300, 1000] {
            let packets = spanning_packets(&bits, piece);
            assert!(
                packets.len() > 3,
                "the fixture spans packets at {piece} bytes"
            );
            // Two frames, so the second can reuse the first's decoder state.
            let (whole, early) = decode_both(width, height, full, &[packets.clone(), packets]);
            assert_eq!(
                early.early_blocks, records,
                "fixture {which}, {piece}-byte packets"
            );
            assert_eq!(early.loss_percent, 0.0);
            early.coefficient_frame().unwrap();
            drop(whole);
        }
    }
}

#[test]
fn batches_preserve_restart_fallback_and_partial_record_order() {
    for which in 0..4 {
        let (container, width, height, full) = fixture(which);
        let packets = spanning_packets(&bitstream(container), 97);
        let data = envelope(&packets);
        let mut whole = Decoder::new(width, height, full).unwrap();
        whole.coefficients(&data).unwrap();
        let mut early = Decoder::new(width, height, full).unwrap();
        for size in [1, 3, 64] {
            for (index, group) in packets.chunks(size).enumerate() {
                early.chunks(
                    group.iter().enumerate().map(|(i, (flags, bytes))| {
                        (index == 0 && i == 0, *flags, bytes.as_slice())
                    }),
                );
            }
            early.coefficients(&data).unwrap();
            assert_eq!(early.source, Source::Early);
            assert_eq!(early.planes, whole.planes);
        }
        early.chunks([(true, 0xf0, &[][..]), (false, 0, &[][..])]);
        early.coefficients(&data).unwrap();
        assert_eq!(early.source, Source::Fallback);
        assert_eq!(early.planes, whole.planes);
        early.flush();
        assert!(early.planes.iter().flatten().all(|&x| x == 0.0));
    }
}

#[test]
fn early_chunks_with_lost_packets_give_the_whole_frames_picture() {
    let (older, width, height, full) = fixture(0);
    let (newer, ..) = fixture(1);
    let first = host_packets(&bitstream(older));
    let second = host_packets(&bitstream(newer));
    let count = second.len();
    for lost in [
        vec![1],
        vec![1, count - 2],
        vec![count - 1],
        (1..count - 1).step_by(2).collect(),
    ] {
        // The second frame lacks packets; its missing records come from the first.
        let frames = [arrived(&first, &[]), arrived(&second, &lost)];
        let (whole, early) = decode_both(width, height, full, &frames);
        assert!(whole.loss_percent != 0.0, "the loss was seen ({lost:?})");
        early.coefficient_frame().unwrap();
    }
}

#[test]
fn chunks_that_do_not_match_the_frame_decode_it_whole() {
    let (container, width, height, full) = fixture(0);
    let packets = arrived(&host_packets(&bitstream(container)), &[]);
    let data = envelope(&packets);
    let mut whole = Decoder::new(width, height, full).unwrap();
    whole.coefficients(&data).unwrap();

    // A chunk the queue dropped.
    let mut early = Decoder::new(width, height, full).unwrap();
    for (i, (flags, payload)) in packets.iter().enumerate() {
        if i != 1 {
            early.chunk(i == 0, *flags, payload);
        }
    }
    early.coefficients(&data).unwrap();
    assert_eq!((early.source, early.early_blocks), (Source::Fallback, 0));
    assert!(early.planes == whole.planes);

    // Chunks of a frame whose start the decoder never saw (the queue dropped its first
    // chunk) count as a fallback, once: the next frame is not marked.
    let mut early = Decoder::new(width, height, full).unwrap();
    for (flags, payload) in &packets[1..] {
        early.chunk(false, *flags, payload);
    }
    early.coefficients(&data).unwrap();
    assert_eq!((early.source, early.first_block_us), (Source::Fallback, 0));
    assert!(early.planes == whole.planes);
    early.coefficients(&data).unwrap();
    assert_eq!(early.source, Source::Frame);

    // A frame over the packet budget is refused and leaves no early state behind.
    let mut early = Decoder::new(width, height, full).unwrap();
    for (i, (flags, payload)) in packets.iter().enumerate() {
        early.chunk(i == 0, *flags, payload);
    }
    let oversized = vec![0u8; rubylight_protocol::pyrowave::MAX_FRAME_BYTES + 1];
    assert!(early.coefficients(&oversized).is_err());
    assert_eq!((early.source, early.early_blocks), (Source::Frame, 0));
    early.coefficients(&data).unwrap();
    assert_eq!(
        early.source,
        Source::Frame,
        "the refused frame took the early state with it"
    );

    // A chunk the decoder cannot parse.
    let mut early = Decoder::new(width, height, full).unwrap();
    for (i, (flags, payload)) in packets.iter().enumerate() {
        early.chunk(i == 0, if i == 1 { 0xf0 } else { *flags }, payload);
    }
    early.coefficients(&data).unwrap();
    assert_eq!(early.source, Source::Fallback);
    assert!(early.planes == whole.planes);

    // Chunks of an abandoned frame do not leak into the next one.
    let mut early = Decoder::new(width, height, full).unwrap();
    for (i, (flags, payload)) in packets.iter().enumerate().take(3) {
        early.chunk(i == 0, *flags, payload);
    }
    for (i, (flags, payload)) in packets.iter().enumerate() {
        early.chunk(i == 0, *flags, payload);
    }
    early.coefficients(&data).unwrap();
    assert_eq!(early.source, Source::Early);
    assert!(early.planes == whole.planes);
}

#[test]
fn a_skipped_frame_leaves_the_records_cache_where_decoding_it_would_have() {
    let (first, width, height, full) = fixture(0);
    let (second, ..) = fixture(1);
    let before = envelope(&arrived(&host_packets(&bitstream(first)), &[]));
    let skipped = arrived(&host_packets(&bitstream(second)), &[]);
    let skipped_data = envelope(&skipped);
    // The frame after the skipped one lost a packet, whose records come from the cache.
    let after = arrived(&host_packets(&bitstream(first)), &[1]);
    let after_data = envelope(&after);
    let started = || {
        let mut decoder = Decoder::new(width, height, full).unwrap();
        decoder.coefficients(&before).unwrap();
        decoder
    };
    let mut decoded = started();
    decoded.coefficients(&skipped_data).unwrap();
    decoded.coefficients(&after_data).unwrap();
    assert!(decoded.loss_percent > 0.0, "the loss was seen");
    // A cache that never took the skipped frame fills the loss from the frame before it.
    let mut stale = started();
    stale.coefficients(&after_data).unwrap();
    assert!(
        stale.planes != decoded.planes,
        "the fixtures tell the two caches apart"
    );

    // What the decoder had of the skipped frame's chunks: none, all, all but one the queue
    // dropped, all but the first, and only the first two.
    let count = skipped.len();
    let had: [Vec<usize>; 5] = [
        Vec::new(),
        (0..count).collect(),
        (0..count).filter(|i| *i != 1).collect(),
        (1..count).collect(),
        (0..2).collect(),
    ];
    for chunks in &had {
        for early_after in [false, true] {
            let mut decoder = started();
            for &i in chunks {
                decoder.chunk(i == 0, skipped[i].0, &skipped[i].1);
            }
            decoder.skip(&skipped_data);
            assert_eq!(
                (decoder.source, decoder.early_blocks, decoder.first_block_us),
                (Source::Frame, 0, 0)
            );
            if early_after {
                for (i, (flags, payload)) in after.iter().enumerate() {
                    decoder.chunk(i == 0, *flags, payload);
                }
            }
            decoder.coefficients(&after_data).unwrap();
            let source = if early_after {
                Source::Early
            } else {
                Source::Frame
            };
            assert_eq!(decoder.source, source, "chunks {chunks:?}");
            assert!(
                decoder.planes == decoded.planes,
                "chunks {chunks:?}, early {early_after}"
            );
            assert_eq!(decoder.loss_percent, decoded.loss_percent);
        }
    }

    // A frame that is no records envelope leaves the cache alone, and its chunks behind.
    let mut decoder = started();
    decoder.coefficients(&skipped_data).unwrap();
    for (i, (flags, payload)) in skipped.iter().enumerate() {
        decoder.chunk(i == 0, *flags, payload);
    }
    decoder.skip(&vec![
        0u8;
        rubylight_protocol::pyrowave::MAX_FRAME_BYTES + 1
    ]);
    decoder.coefficients(&after_data).unwrap();
    assert_eq!(decoder.source, Source::Frame);
    assert!(decoder.planes == decoded.planes);
}

/// `cargo test -p nightjar-desktop --release --bin nightjar -- --ignored --nocapture
/// cpu_costs_of_a_pyrowave_frame`: what a 1080p frame costs on the CPU before the GPU
/// wavelets, in the pieces early decode moves around (docs/early-decode.md).
/// The envelopes `NIGHTJAR_PYROWAVE_DUMP` wrote, in frame order, with their geometry.
pub(super) fn dumped_frames(dir: &std::path::Path) -> Vec<(usize, usize, bool, Vec<u8>)> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            parse_dump_name(&name).map(|geometry| (name, geometry))
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|(name, (w, h, full))| (w, h, full, std::fs::read(dir.join(name)).unwrap()))
        .collect()
}

#[test]
#[ignore = "manual CPU timing"]
fn cpu_costs_of_a_pyrowave_frame() {
    use std::time::Instant;
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    // Entropy decoding, per megabyte of blocks, from the fixtures' own records.
    let mut bytes = 0usize;
    let mut blocks = Vec::new();
    for which in 0..4 {
        let bits = bitstream(fixture(which).0);
        let mut at = 8;
        while at < bits.len() {
            let length = ((word(&bits, at) >> 16) & 0xfff) as usize * 4;
            blocks.push(bits[at..at + length].to_vec());
            bytes += length;
            at += length;
        }
    }
    let mut out = [0.0; 1024];
    let mut magnitudes = [0u32; 1024];
    let rounds: Vec<f64> = (0..200)
        .map(|_| {
            let start = Instant::now();
            for block in &blocks {
                decode_block(block, &mut out, 32, (32, 32), &mut magnitudes).unwrap();
            }
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    println!(
        "entropy decode: {:.2} ms per MB of blocks ({} blocks, {} bytes)",
        median(rounds) * 1e6 / bytes as f64,
        blocks.len(),
        bytes
    );
    // The plane clear and the half conversion of a whole 1080p 4:2:0 frame.
    let mut decoder = Decoder::new(1920, 1080, false).unwrap();
    let clear: Vec<f64> = (0..50)
        .map(|_| {
            let start = Instant::now();
            for plane in &mut decoder.planes {
                plane.fill(0.0);
            }
            decoder.seen.fill(false);
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    println!("plane clear: {:.2} ms", median(clear));
    let convert: Vec<f64> = (0..50)
        .map(|_| {
            let start = Instant::now();
            decoder.coefficient_frame().unwrap();
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    println!(
        "half conversion plus frame allocation: {:.2} ms",
        median(convert)
    );
    // Real frames from `NIGHTJAR_PYROWAVE_DUMP`: the whole CPU side with the stage split.
    let Some(dir) = std::env::var_os("NIGHTJAR_PYROWAVE_FRAMES") else {
        return;
    };
    let frames = dumped_frames(std::path::Path::new(&dir));
    assert!(!frames.is_empty(), "no frame-*.bin envelopes in {dir:?}");
    let (width, height, full, _) = frames[0];
    let mut decoder = Decoder::new(width, height, full).unwrap();
    let mut total = Vec::new();
    for round in 0..3 {
        for &(w, h, f, ref data) in &frames {
            assert_eq!((w, h, f), (width, height, full), "one geometry per dump");
            let start = Instant::now();
            decoder.coefficients(data).unwrap();
            decoder.coefficient_frame().unwrap();
            if round > 0 {
                total.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
    }
    let bytes = frames.iter().map(|f| f.3.len()).sum::<usize>() / frames.len();
    println!(
        "{} real frames of {bytes} bytes, {width}x{height} full={full}: decoder total {:.2} ms median, {:.2} ms p95",
        frames.len(),
        median(total.clone()),
        {
            total.sort_by(f64::total_cmp);
            total[total.len() * 95 / 100]
        }
    );
    println!("stages {}", decoder.stage_summary().unwrap());
}

#[test]
fn dumped_envelopes_are_named_for_their_geometry_and_read_back_in_order() {
    assert_eq!(
        dump_name(1920, 1080, false, 7),
        "frame-1920x1080-420-007.bin"
    );
    assert_eq!(
        parse_dump_name("frame-1920x1080-420-007.bin"),
        Some((1920, 1080, false))
    );
    assert_eq!(
        parse_dump_name("frame-64x32-444-120.bin"),
        Some((64, 32, true))
    );
    assert_eq!(parse_dump_name("frame-64x32-422-001.bin"), None);
    assert_eq!(parse_dump_name("notes.txt"), None);
    let dir = std::env::temp_dir().join(format!("nightjar-dump-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for n in [10u32, 2, 1] {
        std::fs::write(dir.join(dump_name(132, 98, false, n)), [n as u8]).unwrap();
    }
    std::fs::write(dir.join("other.bin"), [9]).unwrap();
    let frames = dumped_frames(&dir);
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(
        frames.iter().map(|f| f.3[0]).collect::<Vec<_>>(),
        [1, 2, 10]
    );
    assert!(frames.iter().all(|f| (f.0, f.1, f.2) == (132, 98, false)));
}

#[test]
fn a_frame_that_fails_to_decode_fails_the_same_way_early() {
    let (container, width, height, full) = fixture(0);
    let mut packets = arrived(&host_packets(&bitstream(container)), &[]);
    // The sequence header names another picture size.
    packets[0].1[8] ^= 1;
    let data = envelope(&packets);
    let mut whole = Decoder::new(width, height, full).unwrap();
    let expected = whole.coefficients(&data);
    assert!(expected.is_err());
    let mut early = Decoder::new(width, height, full).unwrap();
    for (i, (flags, payload)) in packets.iter().enumerate() {
        early.chunk(i == 0, *flags, payload);
    }
    assert_eq!(early.coefficients(&data), expected);
}
