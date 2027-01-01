//! GF(2^16) receive tests: the host's golden packets, blocks past 255 shards, more than four
//! blocks, loss, reordering and duplicates, too much loss, and the odd-length refusal.

use super::*;
use reed_solomon_simd::ReedSolomonEncoder;
use rubylight_protocol::fec_gf16::{
    HEADER_OFFSET, MULTI_FEC_FLAG_GF16, MULTI_FEC_FLAGS_OFFSET, PAYLOAD_OFFSET,
};

/// Packets as the host frames them (`butterpollo_media_policy::fec_gf16`), plaintext: frame
/// header and payload over `slice`-byte shards, `blocks` of at most `per_block` data shards,
/// `percent` parity.
pub(crate) fn frame_packets(
    frame: u32,
    payload: &[u8],
    slice: usize,
    per_block: usize,
    percent: usize,
) -> Vec<Vec<u8>> {
    let total = payload.len() + 8;
    let mut bytes = vec![1, 7, 0, 2];
    let last = total % slice;
    bytes.extend_from_slice(&((if last == 0 { slice } else { last }) as u16).to_le_bytes());
    bytes.extend_from_slice(&[0, 0]);
    bytes.extend_from_slice(payload);
    bytes.resize(total.div_ceil(slice) * slice, 0);
    let shards: Vec<&[u8]> = bytes.chunks(slice).collect();
    let blocks: Vec<&[&[u8]]> = shards.chunks(per_block).collect();
    let mut packets = Vec::new();
    for (index, data) in blocks.iter().enumerate() {
        let parity_count = (data.len() * percent).div_ceil(100);
        let parity: Vec<Vec<u8>> = if parity_count == 0 {
            Vec::new()
        } else {
            let mut encoder = ReedSolomonEncoder::new(data.len(), parity_count, slice).unwrap();
            for shard in data.iter() {
                encoder.add_original_shard(shard).unwrap();
            }
            encoder
                .encode()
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
            let mut packet = vec![0u8; PAYLOAD_OFFSET + slice];
            packet[0] = 0x90;
            packet[20..24].copy_from_slice(&frame.to_le_bytes());
            packet[MULTI_FEC_FLAGS_OFFSET] = 0x10 | MULTI_FEC_FLAG_GF16;
            let header = BlockHeader {
                shard_index: i as u16,
                data_shards: data.len() as u16,
                parity_shards: parity_count as u16,
                block_index: index as u8,
                block_count: blocks.len() as u8,
            };
            packet[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(&header.encode());
            packet[PAYLOAD_OFFSET..].copy_from_slice(body);
            packets.push(packet);
        }
    }
    packets
}

fn picture(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 13 + i / 501) as u8).collect()
}

/// Reorders a frame's packets so its final block arrives before every earlier block.
fn final_block_first(packets: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut final_block = Vec::new();
    let mut earlier = Vec::new();
    for packet in packets {
        let header = BlockHeader::decode(&packet[HEADER_OFFSET..]).unwrap();
        if header.block_index + 1 == header.block_count {
            final_block.push(packet);
        } else {
            earlier.push(packet);
        }
    }
    final_block.extend(earlier);
    final_block
}

fn assemble(packets: impl IntoIterator<Item = Vec<u8>>) -> Result<Option<Gf16Frame>, FecError> {
    let mut assembler = Gf16FrameAssembler::default();
    let mut out = None;
    for packet in packets {
        if let Some(frame) = assembler.push(&packet)? {
            out = Some(frame);
        }
    }
    Ok(out)
}

/// The two packets of the host's golden frame (`fec_gf16::tests::a_small_frame_carries_the_golden_header`):
/// ten bytes of 0xAB, frame 7, sequence 0x1234, 1392-byte packets.
fn golden() -> Vec<Vec<u8>> {
    let mut data = vec![0u8; 1392 + 16];
    data[..PAYLOAD_OFFSET + 18].copy_from_slice(&[
        0x90, 0, 0x12, 0x34, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, // RTP
        0, 0x34, 0x12, 0, 7, 0, 0, 0, 7, 0, 0x30, 0, 0x40, 1, 0, 0, // Moonlight
        0, 0, 1, 0, 1, 0, 0, 1, // block header
        1, 12, 0, 5, 18, 0, 0, 0, // frame header
        0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB,
    ]);
    let mut parity = data.clone();
    parity[2..4].copy_from_slice(&[0x12, 0x35]);
    parity[16..20].copy_from_slice(&[0, 0x35, 0x12, 0]);
    parity[24] = 0;
    parity[HEADER_OFFSET] = 1;
    vec![data, parity]
}

#[test]
fn the_hosts_golden_frame_assembles_whole_or_from_its_parity() {
    let expected = Gf16Frame {
        frame_index: 7,
        frame_type: 5,
        host_latency: 12,
        capture_start_host_us: 0,
        data: vec![0xAB; 10],
        recovered: 0,
    };
    assert_eq!(assemble(golden()).unwrap(), Some(expected.clone()));
    // The data packet lost: one parity shard of one data shard rebuilds it.
    let parity_only = golden().split_off(1);
    assert_eq!(
        assemble(parity_only).unwrap(),
        Some(Gf16Frame {
            recovered: 1,
            ..expected
        })
    );
}

#[test]
fn a_block_past_255_shards_recovers_any_loss_up_to_its_parity() {
    let payload = picture(600 * 1368 - 8);
    let packets = frame_packets(9, &payload, 1368, 8192, 20);
    assert_eq!(packets.len(), 720);
    // 100 data and 20 parity shards lost, the rest reordered, every tenth sent twice.
    let mut kept: Vec<Vec<u8>> = packets
        .iter()
        .enumerate()
        .filter(|&(n, _)| !((n < 600 && n % 6 == 1) || (600..620).contains(&n)))
        .map(|(_, p)| p.clone())
        .collect();
    kept.reverse();
    let duplicates: Vec<Vec<u8>> = kept.iter().step_by(10).cloned().collect();
    kept.extend(duplicates);
    let frame = assemble(kept.clone()).unwrap().expect("recovered");
    assert_eq!(frame.data, payload);
    assert_eq!(frame.recovered, 100);
    // One more data shard lost and the frame never completes.
    let one_more: Vec<Vec<u8>> = kept
        .into_iter()
        .filter(|p| {
            BlockHeader::decode(&p[HEADER_OFFSET..])
                .unwrap()
                .shard_index
                != 2
        })
        .collect();
    assert_eq!(assemble(one_more).unwrap(), None);
}

#[test]
fn a_frame_of_more_than_four_blocks_assembles() {
    // Small blocks keep the test quick; the framing is the same at 8192 shards a block.
    let payload = picture(1_100 * 232 - 50);
    let packets = frame_packets(3, &payload, 232, 200, 10);
    let lost: Vec<Vec<u8>> = packets
        .into_iter()
        .enumerate()
        .filter(|(n, _)| n % 211 != 5)
        .map(|(_, p)| p)
        .collect();
    let frame = assemble(lost).unwrap().expect("recovered");
    assert_eq!(frame.data, payload);
    // Six blocks; four of the six lost packets were data.
    assert_eq!(frame.recovered, 4);
}

#[test]
fn a_newer_frame_drops_the_one_in_progress_and_older_packets_are_ignored() {
    let first = frame_packets(10, &picture(5_000), 1368, 8192, 20);
    let second = frame_packets(11, &picture(3_000), 1368, 8192, 20);
    let mut assembler = Gf16FrameAssembler::default();
    assert_eq!(assembler.push(&first[0]).unwrap(), None);
    let mut done = None;
    for packet in &second {
        if let Some(frame) = assembler.push(packet).unwrap() {
            done = Some(frame);
        }
    }
    assert_eq!(done.unwrap().data, picture(3_000));
    assert_eq!(assembler.frames_dropped, 1);
    // The older frame's packets, and the finished frame's again, change nothing.
    for packet in first.iter().chain(&second) {
        assert_eq!(assembler.push(packet).unwrap(), None);
    }
    assert_eq!(assembler.frames_dropped, 1);
}

#[test]
fn malformed_packets_are_refused() {
    let mut assembler = Gf16FrameAssembler::default();
    let mut packet = golden().remove(0);
    let mut moonlight = packet.clone();
    moonlight[MULTI_FEC_FLAGS_OFFSET] = 0x10;
    assert_eq!(assembler.push(&moonlight), Err(FecError::BadShards));
    assert_eq!(
        assembler.push(&packet[..packet.len() - 1]),
        Err(FecError::BadShards),
        "odd payload"
    );
    packet[HEADER_OFFSET + 7] = 0;
    assert_eq!(
        assembler.push(&packet),
        Err(FecError::BadShards),
        "no blocks"
    );
}

#[test]
fn the_decoder_checks_its_shards() {
    let mut decoder = Gf16Decoder::default();
    let mut buf = [0u8; 4 * 8];
    let mut slots: Vec<&mut [u8]> = buf.chunks_mut(8).collect();
    let have = [true, true, false, false];
    let parity: &[u8] = &[0u8; 8];
    assert_eq!(
        decoder.reconstruct(2, &mut slots, &have, &[(0, parity)]),
        Err(FecError::TooFewShards)
    );
    assert_eq!(
        decoder.reconstruct(2, &mut slots, &have, &[(2, parity), (0, parity)]),
        Err(FecError::BadShards)
    );
    assert_eq!(
        decoder.reconstruct(2, &mut slots, &have, &[(0, &parity[..6]), (1, parity)]),
        Err(FecError::BadShards)
    );
    assert_eq!(
        decoder.reconstruct(2, &mut slots, &[true; 3], &[]),
        Err(FecError::BadShards)
    );
    let mut odd = [0u8; 2 * 7];
    let mut odd_slots: Vec<&mut [u8]> = odd.chunks_mut(7).collect();
    assert_eq!(
        decoder.reconstruct(1, &mut odd_slots, &[true, false], &[(0, &[0u8; 7][..])]),
        Err(FecError::BadShards)
    );
    // Nothing missing: nothing to do.
    assert_eq!(decoder.reconstruct(2, &mut slots, &[true; 4], &[]), Ok(()));
}

#[test]
fn assembler_recycles_blocks_across_varying_frame_sizes_and_recovery() {
    let mut assembler = Gf16FrameAssembler::default();
    let payloads: Vec<Vec<u8>> = vec![
        (0u8..=255).cycle().take(4000).collect(),
        (50u8..=255).cycle().take(900).collect(),
        (11u8..=255).cycle().take(6500).collect(),
    ];
    for (idx, payload) in payloads.iter().enumerate() {
        let frame_no = (idx + 1) as u32;
        let packets = frame_packets(frame_no, payload, 64, 16, 25);
        // Drop the first data shard of block 0 on every frame to exercise parity recovery with recycled buffers.
        let mut assembled = None;
        for (i, packet) in packets.iter().enumerate() {
            if i == 0 {
                continue;
            }
            if let Some(frame) = assembler.push(packet).unwrap() {
                assembled = Some(frame);
                break;
            }
        }
        let frame = assembled.expect("frame rebuilt from recycled blocks");
        assert_eq!(frame.frame_index, frame_no);
        assert_eq!(frame.data, *payload);
        assert_eq!(frame.recovered, 1);
    }
}

#[test]
fn a_jumbo_frame_gives_its_memory_back_to_a_normal_stream() {
    let mut assembler = Gf16FrameAssembler::default();
    // A jumbo frame: 8160-byte shards, 512 of them in one block (some 4 MiB of shards).
    let jumbo = picture(512 * 8160 - 8);
    for packet in &frame_packets(1, &jumbo, 8160, 8192, 20) {
        assembler.push(packet).unwrap();
    }
    let held = assembler.blocks[0].as_ref().unwrap().data.capacity();
    assert!(held > 4_000_000, "the jumbo block holds {held} bytes");
    // Back to a normal stream: 1368-byte shards, so the jumbo block's buffers are given back
    // when the next frame starts.
    let normal = picture(200 * 1368 - 8);
    for packet in &frame_packets(2, &normal, 1368, 8192, 20) {
        assembler.push(packet).unwrap();
    }
    let block = assembler.blocks[0].as_ref().unwrap();
    let data_need = 200 * 1368;
    let parity_need = 40 * 1368;
    assert!(
        block.data.capacity() <= data_need * RETAIN_FACTOR,
        "the jumbo data buffer was given back: {} bytes",
        block.data.capacity()
    );
    assert!(
        block.parity_data.capacity() <= parity_need * RETAIN_FACTOR,
        "the jumbo parity buffer was given back: {} bytes",
        block.parity_data.capacity()
    );
    assert!(assembler.retained_bytes() <= MAX_RECYCLED_BYTES);
}

#[test]
fn a_steady_stream_reuses_its_block_buffers_without_reallocating() {
    let mut assembler = Gf16FrameAssembler::default();
    let payload = picture(200 * 1368 - 8);
    for packet in &frame_packets(1, &payload, 1368, 8192, 20) {
        assembler.push(packet).unwrap();
    }
    let (data, parity) = {
        let block = assembler.blocks[0].as_ref().unwrap();
        (
            (block.data.as_ptr(), block.data.capacity()),
            (block.parity_data.as_ptr(), block.parity_data.capacity()),
        )
    };
    // Frames of the same shape, one after the other, keep the block's buffers.
    for frame in 2..=3 {
        for packet in &frame_packets(frame, &payload, 1368, 8192, 20) {
            assembler.push(packet).unwrap();
        }
        let block = assembler.blocks[0].as_ref().unwrap();
        assert_eq!(
            (block.data.as_ptr(), block.data.capacity()),
            data,
            "frame {frame} reuses the data buffer"
        );
        assert_eq!(
            (block.parity_data.as_ptr(), block.parity_data.capacity()),
            parity,
            "frame {frame} reuses the parity buffer"
        );
    }
}

#[test]
fn a_multiblock_frame_whose_small_final_block_arrives_first_reuses_block_buffers() {
    let mut assembler = Gf16FrameAssembler::default();
    // 9 data shards in blocks of 8: block 0 has 8, final block 1 has 1. All share 1000-byte
    // shards, so block 0's buffer must survive block 1 arriving first for the next frame.
    let payload = picture(9 * 1000 - 8);
    let mut completed = false;
    for packet in &frame_packets(1, &payload, 1000, 8, 20) {
        completed |= assembler.push(packet).unwrap().is_some();
    }
    assert!(completed, "frame 1 assembled");
    let buffers = |assembler: &Gf16FrameAssembler| {
        assembler
            .blocks
            .iter()
            .flatten()
            .map(|block| {
                (
                    block.data.as_ptr(),
                    block.data.capacity(),
                    block.parity_data.as_ptr(),
                    block.parity_data.capacity(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = buffers(&assembler);
    assert_eq!(before.len(), 2);
    assert!(
        before[0].1 >= 8 * 1000,
        "block 0 allocated room for 8 shards: {}",
        before[0].1
    );
    let second = final_block_first(frame_packets(2, &payload, 1000, 8, 20));
    let mut out = None;
    for packet in &second {
        if let Some(frame) = assembler.push(packet).unwrap() {
            out = Some(frame);
        }
    }
    assert_eq!(out.unwrap().frame_index, 2);
    assert_eq!(
        buffers(&assembler),
        before,
        "arriving final block first keeps both reused blocks' buffers intact"
    );
}

#[test]
fn alternating_frame_sizes_keep_recycled_block_capacities() {
    let mut assembler = Gf16FrameAssembler::default();
    let large = picture(9 * 1000 - 8); // blocks of 8 + 1 data shards
    let small = picture(2 * 1000 - 8); // one block of 2 data shards
    let push_frame = |assembler: &mut Gf16FrameAssembler, frame: u32, payload: &[u8]| {
        let mut out = None;
        for packet in &frame_packets(frame, payload, 1000, 8, 20) {
            if let Some(done) = assembler.push(packet).unwrap() {
                out = Some(done);
            }
        }
        assert_eq!(out.unwrap().frame_index, frame);
    };
    push_frame(&mut assembler, 1, &large);
    push_frame(&mut assembler, 2, &small);
    assert!(
        assembler
            .recycled
            .iter()
            .any(|block| block.data.capacity() >= 8 * 1000),
        "the small frame kept the recycled 8-shard buffer: {:?}",
        assembler
            .recycled
            .iter()
            .map(|block| block.data.capacity())
            .collect::<Vec<_>>()
    );
    for frame in 3..=10 {
        let payload = if frame % 2 == 0 { &small } else { &large };
        push_frame(&mut assembler, frame, payload);
        assert!(
            assembler
                .blocks
                .iter()
                .flatten()
                .chain(assembler.recycled.iter())
                .all(|block| block.data.capacity() >= 8 * 1000),
            "every block keeps the large frame's capacity after frame {frame}"
        );
    }
}

#[test]
fn push_into_reuses_buffer_and_rejects_finished_or_older_frames() {
    let mut assembler = Gf16FrameAssembler::default();
    let large: Vec<u8> = (0u8..=255).cycle().take(5000).collect();
    let small: Vec<u8> = (77u8..=255).cycle().take(600).collect();
    let mut scratch = Vec::with_capacity(8192);
    let initial_ptr = scratch.as_ptr();

    let packets1 = frame_packets(10, &large, 64, 16, 25);
    assert!(!assembler.rejects_frame(10));
    let mut got1 = None;
    for pkt in &packets1 {
        if let Some(frame) = assembler.push_into(pkt, &mut scratch).unwrap() {
            got1 = Some(frame);
            break;
        }
    }
    let frame1 = got1.expect("frame 10 assembled");
    assert_eq!(frame1.data, large);
    assert_eq!(
        frame1.data.as_ptr(),
        initial_ptr,
        "scratch allocation reused"
    );
    assert!(assembler.rejects_frame(10), "finished frame is rejected");
    assert!(assembler.rejects_frame(9), "older frame is rejected");
    assert!(!assembler.rejects_frame(11), "newer frame is accepted");
    scratch = frame1.data;
    scratch.clear();

    // Smaller frame reuses the block backing buffers without shrinking or re-zeroing them.
    let packets2 = frame_packets(11, &small, 64, 16, 25);
    let mut got2 = None;
    for pkt in &packets2 {
        if let Some(frame) = assembler.push_into(pkt, &mut scratch).unwrap() {
            got2 = Some(frame);
            break;
        }
    }
    let frame2 = got2.expect("frame 11 assembled");
    assert_eq!(frame2.data, small);
    assert_eq!(
        frame2.data.as_ptr(),
        initial_ptr,
        "scratch allocation reused for smaller frame"
    );
    let block0 = assembler.blocks[0].as_ref().unwrap();
    assert!(block0.data.len() > block0.data_len);
    assert_eq!(
        block0.parity_data.capacity(),
        0,
        "clean 0%-loss frames must not allocate parity_data"
    );
}

#[test]
fn push_into_does_not_latch_finished_on_header_or_dimension_error() {
    // 1) If `finish_frame` rejects a corrupted GF(2^16) frame header after `block.finish()`,
    // `finished` must remain false so advancing to the next frame counts it as dropped.
    let mut assembler = Gf16FrameAssembler::default();
    let mut frame1 = frame_packets(1, &picture(900), 600, 100, 20);
    // Data shards = 2 (bytes 0..8 = header + payload; corrupt `last_payload_len` > slice).
    frame1[0][PAYLOAD_OFFSET + 4..PAYLOAD_OFFSET + 6].copy_from_slice(&(605u16).to_le_bytes());
    assert!(matches!(assembler.push(&frame1[0]), Ok(None)));
    assert!(assembler.push(&frame1[1]).is_err());
    assert_eq!(assembler.current_frame(), Some(1));
    assert_eq!(assembler.frames_dropped, 0);

    let frame2_payload = picture(900);
    let frame2 = frame_packets(2, &frame2_payload, 600, 100, 20);
    let mut out = None;
    for pkt in &frame2[..2] {
        if let Some(f) = assembler.push(pkt).expect("frame 2 clean") {
            out = Some(f);
        }
    }
    let assembled2 = out.expect("frame 2 must assemble cleanly");
    assert_eq!(assembled2.data, frame2_payload);
    assert_eq!(
        assembler.frames_dropped, 1,
        "failed frame 1 must increment frames_dropped on frame transition"
    );

    // 2) Mismatched shard dimensions/payload sizes must return Err without mutating the active frame.
    let frame3_payload = picture(900);
    let frame3 = frame_packets(3, &frame3_payload, 600, 100, 20);
    assert!(matches!(assembler.push(&frame3[0]), Ok(None)));
    assert_eq!(assembler.current_frame(), Some(3));
    assert_eq!(assembler.shard_counts(), (2, 1, 1, 0));

    let mut wrong_len = frame3[1].clone();
    wrong_len.truncate(wrong_len.len() - 8);
    assert!(assembler.push(&wrong_len).is_err());
    assert_eq!(assembler.current_frame(), Some(3));
    assert_eq!(assembler.shard_counts(), (2, 1, 1, 0));

    let mut wrong_count = frame3[1].clone();
    let bad_hdr = BlockHeader {
        shard_index: 1,
        data_shards: 3,
        parity_shards: 1,
        block_index: 0,
        block_count: 1,
    };
    wrong_count[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(&bad_hdr.encode());
    assert!(assembler.push(&wrong_count).is_err());
    assert_eq!(assembler.current_frame(), Some(3));
    assert_eq!(assembler.shard_counts(), (2, 1, 1, 0));

    // Real shard 1 still completes frame 3 cleanly.
    let assembled3 = assembler
        .push(&frame3[1])
        .expect("real shard 1 succeeds")
        .expect("frame 3 completes");
    assert_eq!(assembled3.data, frame3_payload);

    // 3) An undersized single-shard frame must fail before switching current_frame.
    let frame4_payload = picture(900);
    let frame4 = frame_packets(4, &frame4_payload, 600, 100, 20);
    assert!(matches!(assembler.push(&frame4[0]), Ok(None)));
    let mut bad_single = vec![0u8; PAYLOAD_OFFSET + 4];
    bad_single[0] = 0x90;
    bad_single[20..24].copy_from_slice(&5u32.to_le_bytes());
    bad_single[MULTI_FEC_FLAGS_OFFSET] = 0x10 | MULTI_FEC_FLAG_GF16;
    bad_single[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(
        &BlockHeader {
            shard_index: 0,
            data_shards: 1,
            parity_shards: 0,
            block_index: 0,
            block_count: 1,
        }
        .encode(),
    );
    assert!(assembler.push(&bad_single).is_err());
    assert_eq!(assembler.current_frame(), Some(4));
    let assembled4 = assembler
        .push(&frame4[1])
        .expect("frame 4 unaffected")
        .expect("frame 4 completes");
    assert_eq!(assembled4.data, frame4_payload);
}

fn synthetic_gf16_packet(frame: u32, header: BlockHeader, shard_bytes: usize) -> Vec<u8> {
    let mut pkt = vec![0u8; PAYLOAD_OFFSET + shard_bytes];
    pkt[0] = 0x90;
    pkt[20..24].copy_from_slice(&frame.to_le_bytes());
    pkt[MULTI_FEC_FLAGS_OFFSET] = 0x10 | MULTI_FEC_FLAG_GF16;
    pkt[HEADER_OFFSET..PAYLOAD_OFFSET].copy_from_slice(&header.encode());
    pkt
}

#[test]
fn oom_cap_rejects_oversized_single_block_and_cumulative_multiblock_frames() {
    // 1) A single forged packet claiming 8192 * 8168 (~66.9 MiB) must be rejected before
    // allocating or disturbing an in-progress valid frame.
    let mut assembler = Gf16FrameAssembler::default();
    let valid_payload = picture(900);
    let valid_frame = frame_packets(10, &valid_payload, 600, 100, 20);
    assert_eq!(assembler.push(&valid_frame[0]), Ok(None));

    let huge_single = synthetic_gf16_packet(
        11,
        BlockHeader {
            shard_index: 0,
            data_shards: 8192,
            parity_shards: 8192,
            block_index: 0,
            block_count: 16,
        },
        8168,
    );
    assert_eq!(assembler.push(&huge_single), Err(FecError::BadShards));
    assert_eq!(
        assembler.current_frame(),
        Some(10),
        "oversized packet must not retire valid in-progress frame"
    );
    let assembled = assembler
        .push(&valid_frame[1])
        .expect("in-progress frame stays intact")
        .expect("frame 10 completes");
    assert_eq!(assembled.data, valid_payload);

    // 2) Cumulative active-frame bytes across blocks must stay <= max_frame_bytes
    // (blocks a 16-block 2.14 GiB OOM DoS attempt).
    let mut bounded = Gf16FrameAssembler::default();
    bounded.set_max_frame_bytes(8 * 1024);
    for block_idx in 0..4u8 {
        let pkt = synthetic_gf16_packet(
            20,
            BlockHeader {
                shard_index: 0,
                data_shards: 3, // 3 * 1024 = 3072 bytes per block
                parity_shards: 3,
                block_index: block_idx,
                block_count: 4,
            },
            1024,
        );
        let res = bounded.push(&pkt);
        if block_idx < 2 {
            // 3072 and 6144 <= 8192
            assert_eq!(res, Ok(None), "block {block_idx} fits cap");
        } else {
            // 9216 > 8192
            assert_eq!(
                res,
                Err(FecError::BadShards),
                "block {block_idx} must be rejected past max_frame_bytes"
            );
        }
    }
    let allocated_data: usize = bounded.blocks.iter().flatten().map(|b| b.data_len).sum();
    assert!(allocated_data <= 8 * 1024);

    // 3) Default MAX_FRAME_BYTES cap rejects cumulative blocks exceeding ~32 MiB.
    let mut default_cap = Gf16FrameAssembler::default();
    // Each block claims 2500 * 8000 = 20_000_000 bytes (< 33.5 MiB), so block 0 fits and
    // block 1 (cumulative 40_000_000 > MAX_FRAME_BYTES) is rejected without allocating.
    let b0 = synthetic_gf16_packet(
        30,
        BlockHeader {
            shard_index: 0,
            data_shards: 2500,
            parity_shards: 0,
            block_index: 0,
            block_count: 2,
        },
        8000,
    );
    let b1 = synthetic_gf16_packet(
        30,
        BlockHeader {
            shard_index: 0,
            data_shards: 2500,
            parity_shards: 0,
            block_index: 1,
            block_count: 2,
        },
        8000,
    );
    assert_eq!(default_cap.push(&b0), Ok(None));
    assert_eq!(default_cap.push(&b1), Err(FecError::BadShards));
    assert!(default_cap.blocks[1].is_none());
}

#[test]
fn parity_shards_exceeding_data_shards_are_rejected() {
    let mut assembler = Gf16FrameAssembler::default();
    let bogus = synthetic_gf16_packet(
        1,
        BlockHeader {
            shard_index: 0,
            data_shards: 4,
            parity_shards: 5,
            block_index: 0,
            block_count: 1,
        },
        64,
    );
    assert_eq!(assembler.push(&bogus), Err(FecError::BadShards));
    assert_eq!(assembler.current_frame(), None);
}

#[test]
fn clean_zero_loss_frames_allocate_zero_parity_while_lossy_recovery_works() {
    let mut assembler = Gf16FrameAssembler::default();

    // 1) Clean 0%-loss single-block frame: neither parity_data nor parity_have allocates.
    let p1 = picture(32 * 256 - 8);
    let pkts1 = frame_packets(1, &p1, 256, 64, 50);
    let mut out1 = None;
    for pkt in &pkts1 {
        if let Some(frame) = assembler.push(pkt).unwrap() {
            out1 = Some(frame);
        }
    }
    assert_eq!(out1.unwrap().data, p1);
    for block in assembler.blocks.iter().flatten() {
        assert_eq!(block.parity_data.capacity(), 0);
        assert_eq!(block.parity_have.capacity(), 0);
    }

    // 2) Clean 0%-loss multi-block frame (where block 0's parity arrives while block 1 is
    // still in flight): parity_data still allocates 0 bytes across every block.
    let p2 = picture(20 * 256 - 8);
    let pkts2 = frame_packets(2, &p2, 256, 8, 50);
    let mut out2 = None;
    for pkt in &pkts2 {
        if let Some(frame) = assembler.push(pkt).unwrap() {
            out2 = Some(frame);
        }
    }
    assert_eq!(out2.unwrap().data, p2);
    for block in assembler.blocks.iter().flatten() {
        assert_eq!(
            block.parity_data.capacity(),
            0,
            "0%-loss multiblock frame must not allocate parity_data"
        );
    }

    // 3) Lossy frame triggers lazy parity allocation and recovers lost shards 100%, then
    // a subsequent smaller lossy frame reuses the parity allocation without shrinking.
    let p3 = picture(16 * 256 - 8);
    let pkts3 = frame_packets(3, &p3, 256, 16, 50);
    let mut out3 = None;
    for (idx, pkt) in pkts3.iter().enumerate() {
        if idx == 1 || idx == 5 || idx == 9 {
            continue; // drop 3 data shards
        }
        if let Some(frame) = assembler.push(pkt).unwrap() {
            out3 = Some(frame);
            break;
        }
    }
    let frame3 = out3.expect("lossy frame 3 must recover from lazy parity allocation");
    assert_eq!(frame3.data, p3);
    assert_eq!(frame3.recovered, 3);
    let b0_cap = assembler.blocks[0].as_ref().unwrap().parity_data.capacity();
    assert!(b0_cap >= 8 * 256);

    let p4 = picture(8 * 256 - 8);
    let pkts4 = frame_packets(4, &p4, 256, 16, 50);
    let mut out4 = None;
    for (idx, pkt) in pkts4.iter().enumerate() {
        if idx == 0 {
            continue;
        }
        if let Some(frame) = assembler.push(pkt).unwrap() {
            out4 = Some(frame);
            break;
        }
    }
    let frame4 = out4.expect("lossy frame 4 must recover using recycled parity allocation");
    assert_eq!(frame4.data, p4);
    assert_eq!(frame4.recovered, 1);
}

#[test]
fn shard_counts_follow_unique_arrivals_recovery_and_frame_wrap() {
    let source = picture(8 * 64 - 8);
    let packets = frame_packets(u32::MAX, &source, 64, 4, 25);
    let mut assembler = Gf16FrameAssembler::default();
    let mut out = Vec::new();
    let mut header = None;
    for (pos, expected) in [
        (9, (4, 1, 0, 1)),
        (9, (4, 1, 0, 1)),
        (0, (8, 2, 1, 1)),
        (0, (8, 2, 1, 1)),
        (2, (8, 2, 2, 1)),
        (1, (8, 2, 3, 1)),
        (4, (8, 2, 3, 2)),
        (5, (8, 2, 4, 2)),
        (7, (8, 2, 5, 2)),
        (8, (8, 2, 6, 2)),
    ] {
        let result = assembler
            .push_with_header(&packets[pos], &mut out, &mut header)
            .unwrap();
        assert_eq!(header.unwrap().block_index, (pos / 5) as u8);
        assert_eq!(assembler.shard_counts(), expected);
        if pos == 8 {
            assert_eq!(result.unwrap().recovered, 2);
        } else {
            assert!(result.is_none());
        }
    }
    assert!(
        assembler
            .push_with_header(&[], &mut out, &mut header)
            .is_err()
    );
    assert!(header.is_none());
    assert_eq!(assembler.shard_counts(), (8, 2, 6, 2));
    let next = frame_packets(0, &source, 64, 8, 0);
    assembler.push(&next[1]).unwrap();
    assert_eq!(assembler.shard_counts(), (8, 0, 1, 0));
}
