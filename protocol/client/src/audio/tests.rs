use super::*;
use crate::fec::{AUDIO_PARITY_MATRIX, ReedSolomon};

/// Data packets plus two parity packets after every fourth, as GFE and Sunshine send them.
fn stream(count: u16, size: usize) -> Vec<Vec<u8>> {
    stream_of(
        (0..count)
            .map(|seq| (0..size).map(|i| (i as u16 ^ seq) as u8).collect())
            .collect(),
    )
}

/// [`stream`] of the given payloads, which must all have the same size.
fn stream_of(payloads: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();
    let mut out = Vec::new();
    let mut block: Vec<Vec<u8>> = Vec::new();
    for (seq, payload) in payloads.into_iter().enumerate() {
        let seq = seq as u16;
        let size = payload.len();
        let mut p = vec![0x80, 97];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&(u32::from(seq) * 5).to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(&payload);
        out.push(p);
        block.push(payload);
        if block.len() == 4 {
            let mut shards = block.clone();
            shards.push(vec![0; size]);
            shards.push(vec![0; size]);
            let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
            rs.encode(&mut refs, size).unwrap();
            for (index, shard) in shards[4..].iter().enumerate() {
                let mut p = vec![0x80, 127];
                p.extend_from_slice(&(seq + 1 + index as u16).to_be_bytes());
                p.extend_from_slice(&[0; 8]);
                p.push(index as u8);
                p.push(97);
                p.extend_from_slice(&(seq - 3).to_be_bytes());
                p.extend_from_slice(&(u32::from(seq - 3) * 5).to_be_bytes());
                p.extend_from_slice(&[0; 4]);
                p.extend_from_slice(shard);
                out.push(p);
            }
            block.clear();
        }
    }
    out
}

fn config() -> AudioConfig {
    AudioConfig {
        packet_duration_ms: 5,
        encryption: None,
    }
}

fn run(rx: &mut AudioReceiver, packets: &[Vec<u8>]) -> Vec<Option<Vec<u8>>> {
    let mut played = Vec::new();
    for packet in packets {
        rx.receive(packet, 0, &mut |out| {
            played.push(match out {
                AudioOutput::Packet(p) => Some(p.to_vec()),
                AudioOutput::Lost => None,
            })
        });
    }
    played
}

#[test]
fn drops_backlog_then_plays_in_order() {
    let packets = stream(200, 60);
    let mut rx = AudioReceiver::new(config());
    let played = run(&mut rx, &packets);
    // 100 data packets of backlog; their block's parity synchronizes the queue on seq 100.
    assert_eq!(played.len(), 100);
    assert!(played.iter().all(Option::is_some));
    assert_eq!(played[0].as_deref(), Some(&packets[150][12..]));
}

#[test]
fn live_reads_end_the_drop_after_catching_up_even_with_regular_kernel_timestamps() {
    let packets = stream(200, 60);
    for burst in [0, 60, 100] {
        let mut rx = AudioReceiver::new(config());
        let mut first = None;
        // The socket filled during setup. Read the backlog in groups, then two live
        // packets every 10 ms. Every packet carries a paced kernel timestamp.
        let mut read_us = 500_000;
        for (block, group) in packets.as_chunks::<6>().0.iter().enumerate() {
            for batch in [&group[..2], &group[2..]] {
                let before = rx.startup_packets();
                for p in batch {
                    let arrival = u64::from(u16::from_be_bytes([p[2], p[3]])) * 5_000;
                    rx.receive(p, arrival, &mut |out| {
                        let AudioOutput::Packet(data) = out else {
                            panic!("unexpected loss");
                        };
                        first.get_or_insert(data[0]);
                    });
                }
                rx.finish_startup_read(before, read_us, false);
                if block * 4 >= burst {
                    read_us += 10_000;
                }
            }
            if (block + 1) * 4 <= burst {
                assert_eq!(rx.packets_to_drop as usize, 100 - (block + 1) * 4);
                assert_eq!(first, None);
                read_us += 5_000;
            }
        }
        let first = first.unwrap() as usize;
        if burst == 100 {
            assert_eq!(first, 100);
        } else {
            assert!(
                (burst + 16..=burst + 32).contains(&first),
                "{burst}: {first}"
            );
        }
    }
}

#[test]
fn one_live_block_can_end_startup_only_when_the_socket_drains() {
    let packets = stream(28, 60);
    let mut rx = AudioReceiver::new(config());
    // Each group contains four data packets and two parity packets. The first
    // probe still finds a backlog, so keep dropping until a later empty read.
    let mut probing = false;
    for (group, read_us, probe) in [
        (0, 0, false),
        (1, 20_000, true),
        (2, 20_000, true),
        (3, 20_000, false),
        (4, 40_000, true),
    ] {
        let before = rx.startup_packets();
        // The socket delivers the parity in a separate read.
        for batch in packets[group * 6..][..6].chunks(4) {
            let pending = rx.startup_packets();
            assert!(run(&mut rx, batch).is_empty());
            probing = rx.finish_startup_read(pending, read_us, probing);
            assert_eq!(probing, probe);
        }
        assert_eq!(rx.startup_packets(), before - 4);
    }
    rx.receive_timeout();
    let played = run(&mut rx, &packets[30..]);
    assert_eq!(played.len(), 4);
    assert_eq!(played[0].as_deref(), Some(&packets[36][12..]));
    assert_eq!(rx.stats().packet_count_fec_failed, 0);
}

#[test]
fn startup_measures_the_negotiated_duration_and_restarts_after_a_stall() {
    for packet_us in [1_134, 5_000, 6_803, 20_000, 32_000] {
        let mut rx = AudioReceiver::new(config());
        rx.set_packet_duration_us(packet_us);
        let mut now = 0;
        for n in 0.. {
            if n == 3 {
                now += 80_000;
            }
            let before = rx.startup_packets();
            rx.packets_to_drop -= 1;
            rx.finish_startup_read(before, now, false);
            if rx.packets_to_drop == 0 {
                assert_eq!(n, 3 + 100_000_u32.div_ceil(packet_us).max(4));
                break;
            }
            now += u64::from(packet_us);
        }
    }
}

#[test]
fn chunked_dolby_startup_probes_until_the_first_empty_read() {
    // All chunks in one frame share a timestamp. Deliver them in separate
    // reads, including a burst of old frames left on the socket at reconnect.
    let mut skipped = Vec::new();
    for chunks in 1..=3 {
        for backlog in [0, 4] {
            let mut rx = AudioReceiver::new(AudioConfig {
                packet_duration_ms: 32,
                ..config()
            });
            rx.assemble_frames();
            let mut probing = false;
            let mut packets = stream(16 * chunks, 60).into_iter().filter(|p| p[1] == 97);
            for frame in 0..16 {
                for _ in 0..chunks {
                    let mut packet = packets.next().unwrap();
                    packet[4..8].copy_from_slice(&(frame * 32u32).to_be_bytes());
                    let before = rx.startup_packets();
                    let now = u64::from(frame.saturating_sub(backlog)) * 32_000;
                    rx.receive(&packet, now, &mut |_| panic!("played stale audio"));
                    if before != 0 {
                        probing = rx.finish_startup_read(before, now, probing);
                    }
                }
                // Parity in its own read must not cancel the zero-timeout probe.
                if probing {
                    let before = rx.startup_packets();
                    rx.receive(
                        &[0x80, 127, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
                        0,
                        &mut |_| unreachable!(),
                    );
                    probing = rx.finish_startup_read(before, 0, probing);
                    assert!(probing);
                }
                if probing && frame >= backlog {
                    rx.receive_timeout();
                }
                if rx.packets_to_drop == 0 {
                    skipped.push(frame + 1);
                    break;
                }
            }
        }
    }
    assert_eq!(skipped, [1, 5, 1, 5, 1, 5]);
}

fn ac3_chunks(frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    use rubylight_protocol::audio_ext::{
        CHUNK_BYTES, CHUNK_PAYLOAD_BYTES, ChunkHeader, chunks_for,
    };
    let mut payloads = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        let count = chunks_for(frame.len());
        for (part, piece) in frame.chunks(CHUNK_BYTES).enumerate() {
            let header = ChunkHeader {
                first: part == 0,
                last: part + 1 == count,
                frame_index: index as u16,
            };
            let mut payload = header.encode().to_vec();
            payload.extend_from_slice(piece);
            payload.resize(CHUNK_PAYLOAD_BYTES, 0);
            payloads.push(payload);
        }
    }
    payloads
}

#[test]
fn dolby_chunks_recovered_by_fec_come_out_as_whole_frames() {
    // Eight 640 kbit/s AC3 frames of three chunks each: six FEC blocks.
    let frames: Vec<Vec<u8>> = (0..8u8)
        .map(|index| {
            let mut frame = vec![index + 1; 2560];
            frame[..6].copy_from_slice(&[0x0B, 0x77, 0, 0, 36, 8 << 3]);
            frame
        })
        .collect();
    let payloads = ac3_chunks(&frames);
    let mut packets = stream_of(payloads);
    // Data packets 5 and 6 (block 1, frames 1 and 2) are lost and recovered. The first block
    // only synchronizes the queue, so frame 0 and the start of frame 1 never play.
    packets.retain(|p| ![5u16, 6].contains(&u16::from_be_bytes([p[2], p[3]])) || p[1] != 97);
    let mut rx = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 32,
        ..config()
    });
    rx.assemble_frames();
    assert_eq!(rx.startup_packets(), 15);
    rx.packets_to_drop = 0;
    let played = run(&mut rx, &packets);
    assert_eq!(rx.stats().packet_count_fec_recovered, 2);
    assert_eq!(
        played,
        frames[2..].iter().cloned().map(Some).collect::<Vec<_>>()
    );
}

/// Eight 640 kbit/s AC3 frames (2560 bytes each, the longest AC3 frame), distinct per frame.
fn ac3_640_frames() -> Vec<Vec<u8>> {
    (0..8u8)
        .map(|index| {
            let mut frame: Vec<u8> = (0..2560u32).map(|i| (i % 251) as u8 ^ index).collect();
            frame[..6].copy_from_slice(&[0x0B, 0x77, 0, 0, 36, 8 << 3]);
            frame
        })
        .collect()
}

#[test]
fn unchunked_dolby_frames_over_1400_bytes_arrive_whole_and_fec_repairs_them() {
    const KEY: [u8; 16] = *b"unchunked-dolby!";
    let iv = [0, 0, 0x12, 0x34, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9];
    let frames = ac3_640_frames();
    for encrypted in [false, true] {
        // One frame per packet, as such a host sends them: encrypted with the key id plus the
        // sequence number as IV, then FEC over what goes on the wire.
        let payloads = frames
            .iter()
            .enumerate()
            .map(|(seq, frame)| {
                if !encrypted {
                    return frame.clone();
                }
                let mut packet_iv = [0u8; 16];
                packet_iv[..4].copy_from_slice(&(0x1234 + seq as u32).to_be_bytes());
                crate::crypto::cbc_encrypt(
                    &KEY,
                    &packet_iv,
                    frame,
                    crate::crypto::CbcPadding::Pkcs7,
                )
                .unwrap()
            })
            .collect();
        let mut packets = stream_of(payloads);
        let longest = if encrypted { 12 + 2576 } else { 12 + 2560 };
        assert_eq!(packets[0].len(), longest);
        assert!(packets.iter().all(|p| p.len() > MAX_PACKET_SIZE));
        // Data packets 5 and 6 (block 1) are lost; their 2576-byte parity shards bring them back.
        packets.retain(|p| ![5u16, 6].contains(&u16::from_be_bytes([p[2], p[3]])) || p[1] != 97);
        let mut rx = AudioReceiver::new(AudioConfig {
            packet_duration_ms: 32,
            encryption: encrypted.then_some(AudioEncryption { key: KEY, iv }),
        });
        rx.unchunked_frames();
        assert_eq!(rx.max_packet_size(), MAX_UNCHUNKED_PACKET_SIZE);
        rx.packets_to_drop = 0;
        let played = run(&mut rx, &packets);
        let stats = rx.stats();
        assert_eq!(
            (stats.packet_count_fec_recovered, stats.decrypt_failures),
            (2, 0)
        );
        assert_eq!(stats.packet_count_invalid, 0);
        // The first block only synchronizes the queue.
        assert_eq!(
            played,
            frames[4..].iter().cloned().map(Some).collect::<Vec<_>>(),
            "{encrypted}"
        );
    }
}

#[test]
fn unchunked_packets_that_are_not_frames_are_lost_and_counted() {
    let mut payloads = ac3_640_frames();
    payloads[5] = vec![0x55; 2560];
    let mut rx = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 32,
        ..config()
    });
    rx.unchunked_frames();
    rx.packets_to_drop = 0;
    let played = run(&mut rx, &stream_of(payloads.clone()));
    assert_eq!(played.len(), 4);
    assert_eq!(played[1], None);
    assert_eq!(played[2].as_deref(), Some(&payloads[6][..]));
    assert_eq!(rx.stats().packet_count_invalid, 1);
}

#[test]
fn zero_byte_audio_and_fec_packets_are_rejected() {
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;
    // RTP audio header alone and RTP FEC header with no shard bytes.
    let data = vec![0x80, 97, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut fec = vec![0x80, 127];
    fec.extend_from_slice(&0u16.to_be_bytes());
    fec.extend_from_slice(&[0; 8]);
    fec.extend_from_slice(&[0, 97]);
    fec.extend_from_slice(&0u16.to_be_bytes());
    fec.extend_from_slice(&[0; 8]);
    assert_eq!(data.len(), 12);
    assert_eq!(fec.len(), 24);
    assert!(run(&mut rx, &[data, fec]).is_empty());
    let stats = rx.stats();
    assert_eq!(stats.packet_count_invalid, 1);
    assert_eq!(stats.packet_count_fec_invalid, 1);
    assert_eq!((stats.packet_count_audio, stats.packet_count_fec), (0, 0));

    // As the stream starts they are counted too, and neither end nor shorten the wait for current sound.
    let mut rx = AudioReceiver::new(config());
    let before = rx.packets_to_drop;
    assert!(run(&mut rx, &[vec![0x80, 97, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]]).is_empty());
    rx.receive_timeout();
    assert_eq!(
        (rx.stats().packet_count_invalid, rx.packets_to_drop),
        (1, before)
    );
}

#[test]
fn empty_plaintext_after_decryption_is_not_delivered() {
    // CBC PKCS7 of an empty payload is one block of padding; it decrypts to zero bytes.
    let key = *b"zero-audio-key16";
    let iv = [0, 0, 0x10, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let payloads: Vec<Vec<u8>> = (0..8usize)
        .map(|seq| {
            let mut packet_iv = [0u8; 16];
            packet_iv[..4].copy_from_slice(&(0x1000 + seq as u32).to_be_bytes());
            crate::crypto::cbc_encrypt(&key, &packet_iv, &[], crate::crypto::CbcPadding::Pkcs7)
                .unwrap()
        })
        .collect();
    let mut rx = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 5,
        encryption: Some(AudioEncryption { key, iv }),
    });
    rx.packets_to_drop = 0;
    assert!(run(&mut rx, &stream_of(payloads)).is_empty());
    assert_eq!(rx.stats().packet_count_invalid, 4);
    assert_eq!(rx.stats().decrypt_failures, 0);

    // AEAD authenticated empty plaintext is rejected before queueing.
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};
    let key = [0x55; 16];
    let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, 7);
    let packets: Vec<Vec<u8>> = (0..8u16)
        .map(|seq| {
            let mut packet = Vec::new();
            sealer
                .seal_rtp(97, u32::from(seq) * 5, &[], &mut packet)
                .unwrap();
            packet
        })
        .collect();
    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 7);
    rx.packets_to_drop = 0;
    assert!(run(&mut rx, &packets).is_empty());
    assert_eq!(rx.stats().packet_count_invalid, 8);
    assert_eq!(rx.stats().decrypt_failures, 0);
}

#[test]
fn opus_and_chunked_streams_keep_the_1400_byte_read() {
    // A longer datagram is cut, as in the C core, and the socket reads no more.
    let mut opus = AudioReceiver::new(config());
    let mut chunked = AudioReceiver::new(config());
    chunked.assemble_frames();
    for rx in [&mut opus, &mut chunked] {
        assert_eq!(rx.max_packet_size(), MAX_PACKET_SIZE);
    }
    opus.packets_to_drop = 0;
    let packets = stream(8, 2000);
    let played = run(&mut opus, &packets);
    assert_eq!(played.len(), 4);
    assert_eq!(played[0].as_deref(), Some(&packets[6][12..MAX_PACKET_SIZE]));
}

/// The FEC failures counted after each data packet of `seqs`, given at its time in ms.
fn fec_failures_at(rx: &mut AudioReceiver, seqs: &[(u16, u64)]) -> Vec<u32> {
    let packets = stream(32, 60);
    let data = |seq: u16| {
        packets
            .iter()
            .find(|p| p[1] == 97 && u16::from_be_bytes([p[2], p[3]]) == seq)
            .unwrap()
    };
    seqs.iter()
        .map(|&(seq, ms)| {
            rx.receive(data(seq), ms * 1000, &mut |_| {});
            rx.stats().packet_count_fec_failed
        })
        .collect()
}

#[test]
fn dolby_gives_up_a_block_from_when_the_next_started_arriving() {
    // Seq 0 synchronizes on block 1, which plays; old seq 1 then counts as out of sequence, so
    // the queue waits for block 2's lost seq 10 (its parity is lost too) once block 3 starts.
    let mut seqs = vec![(0, 0), (4, 1), (5, 1), (6, 1), (7, 1), (1, 1)];
    seqs.extend([(8, 10), (9, 10), (11, 10), (12, 42), (13, 50), (14, 53)]);
    let failed = |rx: &mut AudioReceiver| fec_failures_at(rx, &seqs)[6..].to_vec();
    let dolby = || {
        let mut rx = AudioReceiver::new(AudioConfig {
            packet_duration_ms: 32,
            ..config()
        });
        rx.packets_to_drop = 0;
        rx
    };
    // AC3 frames: block 3 started 32 ms after block 2, so 10 ms after that block 2 is lost,
    // not after four 32 ms frames and 10 ms (138 ms).
    let mut rx = dolby();
    rx.assemble_frames();
    assert_eq!(failed(&mut rx), [0, 0, 0, 0, 0, 1]);
    let mut unchunked = dolby();
    unchunked.unchunked_frames();
    assert_eq!(failed(&mut unchunked), [0, 0, 0, 0, 0, 1]);
    // Opus keeps four packet durations and 10 ms: 30 ms after block 2 started.
    let mut opus = AudioReceiver::new(config());
    opus.packets_to_drop = 0;
    assert_eq!(failed(&mut opus), [0, 0, 0, 1, 1, 1]);
}

#[test]
fn the_fourth_shard_drains_the_repaired_tail_in_either_order() {
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};

    let key = [0x42; 16];
    let key_id = 42u32;
    let plain: Vec<_> = (0..8u8).map(|seq| vec![seq; 40]).collect();
    let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, key_id);
    let gcm = plain
        .iter()
        .enumerate()
        .map(|(seq, bytes)| {
            let mut packet = Vec::new();
            sealer
                .seal_rtp(97, seq as u32 * 5, bytes, &mut packet)
                .unwrap();
            packet[12..].to_vec()
        })
        .collect();
    let iv = |seq: u32| {
        let mut iv = [0; 16];
        iv[..4].copy_from_slice(&(key_id + seq).to_be_bytes());
        iv
    };
    let cbc = plain
        .iter()
        .enumerate()
        .map(|(seq, bytes)| {
            crate::crypto::cbc_encrypt(
                &key,
                &iv(seq as u32),
                bytes,
                crate::crypto::CbcPadding::Pkcs7,
            )
            .unwrap()
        })
        .collect();
    for (mode, wire) in [("plain", plain.clone()), ("cbc", cbc), ("gcm", gcm)] {
        let packets = stream_of(wire);
        for order in [
            &[0, 1, 4, 2][..],
            &[0, 1, 2, 4],
            // Redundancy repeats the preceding data after the next send.
            // Lose data 2 and 3, leaving parity 0 followed by the repeat of 2.
            &[0, 1, 0, 1, 4, 2],
        ] {
            let mut rx = AudioReceiver::new(AudioConfig {
                encryption: (mode == "cbc").then(|| AudioEncryption { key, iv: iv(0) }),
                ..config()
            });
            if mode == "gcm" {
                rx.enable_aead(MediaSuite::Aes128Gcm, key, key_id);
            }
            rx.packets_to_drop = 0;
            assert!(run(&mut rx, &packets[..6]).is_empty());
            let mut played = Vec::new();
            for &i in order {
                played.extend(run(&mut rx, &packets[6 + i..=6 + i]));
                if played.len() == 1 {
                    assert_eq!(played[0].as_ref(), Some(&plain[4]));
                }
            }
            assert_eq!(
                played,
                plain[4..].iter().cloned().map(Some).collect::<Vec<_>>(),
                "{mode} {order:?}"
            );
            assert_eq!(rx.stats().packet_count_fec_recovered, 1);
            assert_eq!(rx.stats().decrypt_failures, 0);
            assert!(run(&mut rx, &packets[8..]).is_empty(), "late repeats");
        }
    }
}

#[test]
fn recovers_two_lost_packets_per_block() {
    let packets = stream(200, 60);
    let mut rx = AudioReceiver::new(config());
    rx.receive_timeout();
    let mut skip = packets.clone();
    // Data packets 8 and 10 (block 2) are lost.
    skip.retain(|p| ![8u16, 10].contains(&u16::from_be_bytes([p[2], p[3]])) || p[1] != 97);
    let mut rx2 = AudioReceiver::new(config());
    rx2.packets_to_drop = 0;
    let played = run(&mut rx2, &skip);
    assert!(played.iter().all(Option::is_some));
    assert_eq!(rx2.stats().packet_count_fec_recovered, 2);
    assert_eq!(played[4].as_deref(), Some(&packets[(8 / 4) * 6][12..]));
}

#[test]
fn reordered_packets_drain_buffered_contiguous_packets_immediately() {
    let packets = stream(16, 40);
    let data = |seq: u16| {
        packets
            .iter()
            .find(|p| p[1] == 97 && u16::from_be_bytes([p[2], p[3]]) == seq)
            .unwrap()
    };
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;

    // Synchronize on block 1 (seq 4..=7).
    let _ = run(&mut rx, &[data(0).clone()]);

    // Within a block: [5, 4] arrives -> 5 queues, then 4 triggers HandleNowAndDrain for [4, 5].
    assert!(run(&mut rx, &[data(5).clone()]).is_empty());
    let played = run(&mut rx, &[data(4).clone()]);
    assert_eq!(
        played,
        vec![Some(data(4)[12..].to_vec()), Some(data(5)[12..].to_vec())]
    );

    // Complete block 1 (4..=7) so the queue leaves synchronization, then mark the link as
    // reordering with a late packet from block 0 and test cross-block draining [12, 11] after 8..=10.
    assert_eq!(run(&mut rx, &[data(6).clone()]).len(), 1);
    assert_eq!(run(&mut rx, &[data(7).clone()]).len(), 1);
    assert!(run(&mut rx, &[data(3).clone()]).is_empty());
    assert_eq!(
        run(
            &mut rx,
            &[data(8).clone(), data(9).clone(), data(10).clone()]
        )
        .len(),
        3
    );
    assert!(run(&mut rx, &[data(12).clone()]).is_empty());
    let played = run(&mut rx, &[data(11).clone()]);
    assert_eq!(
        played,
        vec![Some(data(11)[12..].to_vec()), Some(data(12)[12..].to_vec())]
    );
}

#[test]
fn stray_malformed_fec_packets_do_not_latch_incompatible_server() {
    let packets = stream(20, 60);
    let fec = |seq_base: u16| {
        let mut p = vec![0x80, 127];
        p.extend_from_slice(&0x100u16.to_be_bytes());
        p.extend_from_slice(&[0; 8]);
        p.push(0);
        p.push(97);
        p.extend_from_slice(&seq_base.to_be_bytes());
        p.extend_from_slice(&[0; 8]);
        p.extend_from_slice(&[0; 60]);
        p
    };
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;

    // A single malformed base_seq does not turn off FEC; a valid packet resets the streak.
    let _ = run(&mut rx, &[packets[0].clone()]);
    for _ in 0..(queue::INCOMPATIBLE_STREAK - 1) {
        let _ = run(&mut rx, &[fec(5)]);
    }
    // Block 1 (`seq 4..=7`) starts at `packets[6]` and resets the streak before block 2 (`seq 8..=11`).
    let _ = run(&mut rx, &packets[6..12]);
    // Another short burst stays below the streak threshold, so FEC still recovers block 2 (seq 8 & 10 lost).
    for _ in 0..(queue::INCOMPATIBLE_STREAK - 1) {
        let _ = run(&mut rx, &[fec(5)]);
    }
    let mut rest = packets[12..].to_vec();
    rest.retain(|p| ![8u16, 10].contains(&u16::from_be_bytes([p[2], p[3]])) || p[1] != 97);
    let played = run(&mut rx, &rest);
    assert!(played.iter().all(Option::is_some));
    assert_eq!(rx.stats().packet_count_fec_recovered, 2);

    // Reaching INCOMPATIBLE_STREAK in a row latches incompatible_server so audio passes straight through.
    let mut rx2 = AudioReceiver::new(config());
    rx2.packets_to_drop = 0;
    let _ = run(&mut rx2, &[packets[0].clone()]);
    for _ in 0..queue::INCOMPATIBLE_STREAK {
        let _ = run(&mut rx2, &[fec(5)]);
    }
    let single = run(&mut rx2, &[packets[7].clone()]);
    assert_eq!(single, vec![Some(packets[7][12..].to_vec())]);
}

#[test]
fn fec_blocks_stay_bounded_under_future_sequence_flood() {
    let packets = stream(20, 40);
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;
    // Complete block 1 (`seq 4..=7`) so `synchronizing` clears, then send a late OOS packet (`seq 1`)
    // so the queue waits for the reordered head instead of advancing past block 2 immediately.
    let _ = run(&mut rx, &packets[..1]);
    let _ = run(&mut rx, &packets[6..12]);
    let _ = run(&mut rx, &[packets[1].clone()]);

    let mut block2: Vec<_> = packets
        .iter()
        .filter(|p| p[1] == 97 && (8..=11).contains(&u16::from_be_bytes([p[2], p[3]])))
        .cloned()
        .collect();
    // Arrive out of order (`seq 9` before `seq 8`), keeping block 2 active at head.
    let _ = run(&mut rx, &[block2[1].clone()]);
    // Flood distinct future bases beyond MAX_FEC_BLOCKS within `wait_us`.
    for i in 1..(queue::MAX_FEC_BLOCKS + 32) {
        let seq = 12 + (i as u16) * 4;
        let mut p = vec![0x80, 97];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&(u32::from(seq) * 5).to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(&[7; 40]);
        let _ = run(&mut rx, &[p]);
    }
    // Active block 2 remained intact and drains in order once `seq 8, 10, 11` arrive.
    let mut rest_packets = vec![block2.remove(0)];
    rest_packets.extend(block2.into_iter().skip(1));
    let rest = run(&mut rx, &rest_packets);
    assert_eq!(rest.len(), 4);
    assert!(rest.iter().all(Option::is_some));
}

#[test]
fn startup_join_at_0xfffc_delivers_block_zero_without_dropping_it() {
    let make_audio = |seq: u16, fill: u8| {
        let mut p = vec![0x80, 97];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&(u32::from(seq) * 5).to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(&[fill; 40]);
        p
    };
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;

    // First packet lands in the 0xFFFC..=0xFFFF block: next block boundary wraps to 0x0000.
    assert!(run(&mut rx, &[make_audio(0xFFFD, 0xAA)]).is_empty());
    // Remaining packet in 0xFFFC..=0xFFFF is ignored before the wrap boundary.
    assert!(run(&mut rx, &[make_audio(0xFFFF, 0xAB)]).is_empty());

    // Block 0 (seq 0..=3) must play immediately instead of re-triggering startup sync.
    let block0 = [
        make_audio(0, 1),
        make_audio(1, 2),
        make_audio(2, 3),
        make_audio(3, 4),
    ];
    let played = run(&mut rx, &block0);
    assert_eq!(played.len(), 4);
    for (i, out) in played.iter().enumerate() {
        assert_eq!(out.as_deref(), Some(&[i as u8 + 1; 40][..]));
    }
}

#[test]
fn hires_pcm_packet_duration_us_scales_fec_wait_and_initial_drop() {
    // 176.4 kHz 24-bit stereo: 200 samples = 1134 us/packet (wait_us = 4 * 1134 + 10_000 = 14_536 us).
    // With legacy 5 ms it used to stall 30_000 us before giving up on a missing shard.
    let mut rx_fast = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 1,
        encryption: None,
    });
    rx_fast.set_packet_duration_us(1134);
    assert_eq!(rx_fast.packets_to_drop, 500_000 / 1134);
    rx_fast.packets_to_drop = 0;
    // Sync on block 1 (seq 4..=7), deliver late OOS seq 1, then block 2 missing seq 10 + block 3.
    let fast_failures = fec_failures_at(
        &mut rx_fast,
        &[
            (0, 0),
            (4, 1),
            (5, 1),
            (6, 1),
            (7, 1),
            (1, 1),
            (8, 10),
            (9, 10),
            (11, 10),
            (12, 20),
            (13, 24),
            (14, 25),
        ],
    );
    // At 24 ms (14 ms after block 2 started at 10 ms), still within 14_536 us; at 25 ms (15 ms), fails.
    assert_eq!(fast_failures[9..], [0, 0, 1]);

    // 44.1 kHz 16-bit stereo: 300 samples = 6803 us/packet (wait_us = 4 * 6803 + 10_000 = 37_212 us).
    // With legacy 5 ms (30_000 us) it gave up prematurely at 31 ms while block 2 was still arriving.
    let mut rx_slow = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 7,
        encryption: None,
    });
    rx_slow.set_packet_duration_us(6803);
    assert_eq!(rx_slow.packets_to_drop, 500_000 / 6803);
    rx_slow.packets_to_drop = 0;
    let slow_failures = fec_failures_at(
        &mut rx_slow,
        &[
            (0, 0),
            (4, 1),
            (5, 1),
            (6, 1),
            (7, 1),
            (1, 1),
            (8, 10),
            (9, 10),
            (11, 10),
            (12, 41),
            (13, 47),
            (14, 48),
        ],
    );
    // At 47 ms (37 ms after 10 ms), still waits (< 37_212 us); at 48 ms (38 ms > 37_212 us), gives up.
    assert_eq!(slow_failures[9..], [0, 0, 1]);
}

#[test]
fn aead_authenticates_before_queue_sync_and_fec_and_rejects_spoofed_fec() {
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};

    let key = [0x42u8; 16];
    let key_id = 0x1234_5678u32;
    let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, key_id);
    let rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();

    let plaintexts: Vec<Vec<u8>> = (0..12u16).map(|seq| vec![(seq + 1) as u8; 40]).collect();
    let mut data_packets = Vec::new();
    let mut all_packets = Vec::new();
    for (seq, pt) in plaintexts.iter().enumerate() {
        let mut pkt = Vec::new();
        sealer.seal_rtp(97, (seq as u32) * 5, pt, &mut pkt).unwrap();
        data_packets.push(pkt.clone());
        all_packets.push(pkt);
        if seq % 4 == 3 {
            let block_start = seq - 3;
            let shard_len = data_packets[block_start].len() - 12;
            let mut shards: Vec<Vec<u8>> = (block_start..=seq)
                .map(|i| data_packets[i][12..].to_vec())
                .collect();
            shards.push(vec![0; shard_len]);
            shards.push(vec![0; shard_len]);
            let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
            rs.encode(&mut refs, shard_len).unwrap();
            for (idx, shard) in shards[4..].iter().enumerate() {
                let mut fec = vec![0x80, 127];
                fec.extend_from_slice(&((seq + 1 + idx) as u16).to_be_bytes());
                fec.extend_from_slice(&[0; 8]);
                fec.push(idx as u8);
                fec.push(97);
                fec.extend_from_slice(&(block_start as u16).to_be_bytes());
                fec.extend_from_slice(&((block_start as u32) * 5).to_be_bytes());
                fec.extend_from_slice(&0u32.to_be_bytes()); // roc = 0
                fec.extend_from_slice(shard);
                all_packets.push(fec);
            }
        }
    }

    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, key_id);
    let initial_drop = rx.packets_to_drop;

    // Pre-sync flood: 20 forged audio packets + 20 malformed FEC packets must not poison
    // `packets_to_drop`, `received_data`, `oldest_rtp_base_seq`, or `incompatible_server`.
    for i in 0..20u16 {
        let before = rx.startup_packets();
        let mut forged_audio = data_packets[0].clone();
        forged_audio[2..4].copy_from_slice(&(5000 + i).to_be_bytes());
        forged_audio[20] ^= 0xFF;
        let _ = run(&mut rx, &[forged_audio]);

        let mut spoofed_fec = all_packets[4].clone();
        spoofed_fec[14..16].copy_from_slice(&(5001 + i * 4).to_be_bytes()); // unaligned base_seq
        let _ = run(&mut rx, &[spoofed_fec]);
        assert!(!rx.finish_startup_read(before, u64::from(i) * 10_000, false));
    }
    assert_eq!(rx.paced_since, None);
    assert_eq!(rx.packets_to_drop, initial_drop);
    assert!(!rx.received_data);
    assert_eq!(rx.stats().decrypt_failures, 20);

    // Also verify a valid-aligned spoofed FEC before sync cannot set oldest_rtp_base_seq.
    let mut pre_sync_fec = all_packets[4].clone();
    pre_sync_fec[14..16].copy_from_slice(&4000u16.to_be_bytes());
    let _ = run(&mut rx, &[pre_sync_fec]);

    // Real stream: drop seq 5 & 6 (recovered via FEC) and reorder [9, 8] in block 2, plus
    // inject 10 malformed FEC packets mid-stream to verify FEC stays active in AEAD mode.
    rx.packets_to_drop = 0;
    let mut stream = Vec::new();
    stream.push(data_packets[0].clone()); // sync onto block 1 (seq 4..=7)
    for (idx, pkt) in all_packets.iter().enumerate().skip(6) {
        if pkt[1] == 97 {
            let seq = u16::from_be_bytes([pkt[2], pkt[3]]);
            if seq == 5 || seq == 6 {
                continue;
            }
        }
        stream.push(pkt.clone());
        if idx == 8 {
            for _ in 0..10 {
                let mut bad_fec = all_packets[4].clone();
                bad_fec[14..16].copy_from_slice(&9u16.to_be_bytes());
                stream.push(bad_fec);
            }
        }
    }
    // Swap seq 8 and seq 9 in block 2 to exercise pre-decrypted out-of-order buffering.
    let p8 = stream
        .iter()
        .position(|p| p[1] == 97 && u16::from_be_bytes([p[2], p[3]]) == 8)
        .unwrap();
    let p9 = stream
        .iter()
        .position(|p| p[1] == 97 && u16::from_be_bytes([p[2], p[3]]) == 9)
        .unwrap();
    stream.swap(p8, p9);

    let played = run(&mut rx, &stream);
    assert_eq!(rx.stats().packet_count_fec_recovered, 2);
    assert_eq!(rx.stats().decrypt_failures, 20);
    assert_eq!(
        played,
        plaintexts[4..]
            .iter()
            .cloned()
            .map(Some)
            .collect::<Vec<_>>()
    );
}

#[test]
fn decrypt_failure_emits_lost_for_plc_in_cbc_and_aead() {
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};

    // 1) CBC decrypt failure (corrupted padding) must emit AudioOutput::Lost for PLC.
    let key = *b"audio-cbc-key-16";
    let iv = [0, 0, 0x10, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let plain: Vec<Vec<u8>> = (0..8u8).map(|i| vec![i + 10; 24]).collect();
    let cbc_payloads: Vec<Vec<u8>> = plain
        .iter()
        .enumerate()
        .map(|(seq, pt)| {
            let mut piv = [0u8; 16];
            piv[..4].copy_from_slice(&(0x1000 + seq as u32).to_be_bytes());
            crate::crypto::cbc_encrypt(&key, &piv, pt, crate::crypto::CbcPadding::Pkcs7).unwrap()
        })
        .collect();
    let mut cbc_pkts = stream_of(cbc_payloads);
    // Corrupt seq 5 ciphertext tail so PKCS7 padding fails during play().
    let idx5 = cbc_pkts
        .iter()
        .position(|p| p[1] == 97 && u16::from_be_bytes([p[2], p[3]]) == 5)
        .unwrap();
    let last = cbc_pkts[idx5].len() - 1;
    cbc_pkts[idx5][last] ^= 0xFF;

    let mut rx_cbc = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 5,
        encryption: Some(AudioEncryption { key, iv }),
    });
    rx_cbc.packets_to_drop = 0;
    let played_cbc = run(&mut rx_cbc, &cbc_pkts);
    assert_eq!(rx_cbc.stats().decrypt_failures, 1);
    assert_eq!(played_cbc.len(), 4);
    assert_eq!(played_cbc[0].as_deref(), Some(plain[4].as_slice()));
    assert_eq!(played_cbc[1], None);
    assert_eq!(played_cbc[2].as_deref(), Some(plain[6].as_slice()));
    assert_eq!(played_cbc[3].as_deref(), Some(plain[7].as_slice()));

    // 2) AEAD FEC-recovered packet failing authentication in play() must emit AudioOutput::Lost.
    let aead_key = [0x77u8; 16];
    let mut sealer = AudioAeadSealer::new(MediaSuite::ChaCha20Poly1305, &aead_key, 9);
    let rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();
    let mut enc = Vec::new();
    for seq in 0..8u16 {
        let mut p = Vec::new();
        sealer
            .seal_rtp(97, u32::from(seq) * 5, &[seq as u8 + 1; 32], &mut p)
            .unwrap();
        enc.push(p);
    }
    let shard_len = enc[4].len() - 12;
    let mut shards: Vec<Vec<u8>> = (4..8).map(|i| enc[i][12..].to_vec()).collect();
    shards.push(vec![0; shard_len]);
    shards.push(vec![0; shard_len]);
    let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
    rs.encode(&mut refs, shard_len).unwrap();
    // Corrupt parity shard 0 so recovered seq 5 fails AEAD tag check in play().
    shards[4][0] ^= 0x55;
    let mut bad_fec = vec![0x80, 127];
    bad_fec.extend_from_slice(&8u16.to_be_bytes());
    bad_fec.extend_from_slice(&[0; 8]);
    bad_fec.push(0);
    bad_fec.push(97);
    bad_fec.extend_from_slice(&4u16.to_be_bytes());
    bad_fec.extend_from_slice(&(4u32 * 5).to_be_bytes());
    bad_fec.extend_from_slice(&0u32.to_be_bytes());
    bad_fec.extend_from_slice(&shards[4]);

    let mut rx_aead = AudioReceiver::new(config());
    rx_aead.enable_aead(MediaSuite::ChaCha20Poly1305, aead_key, 9);
    rx_aead.packets_to_drop = 0;
    let played_aead = run(
        &mut rx_aead,
        &[
            enc[0].clone(),
            enc[4].clone(),
            enc[6].clone(),
            enc[7].clone(),
            bad_fec,
        ],
    );
    assert_eq!(rx_aead.stats().decrypt_failures, 1);
    assert_eq!(played_aead.len(), 4);
    assert_eq!(played_aead[0].as_deref(), Some(&[5u8; 32][..]));
    assert_eq!(played_aead[1], None);
    assert_eq!(played_aead[2].as_deref(), Some(&[7u8; 32][..]));
    assert_eq!(played_aead[3].as_deref(), Some(&[8u8; 32][..]));
}

fn make_spoofed_fec(
    fec_index: u8,
    base_seq: u16,
    base_timestamp: u32,
    ssrc: u32,
    shard_len: usize,
) -> Vec<u8> {
    let mut fec = vec![0x80, 127];
    fec.extend_from_slice(
        &base_seq
            .wrapping_add(4 + u16::from(fec_index))
            .to_be_bytes(),
    );
    fec.extend_from_slice(&[0; 8]);
    fec.push(fec_index);
    fec.push(97);
    fec.extend_from_slice(&base_seq.to_be_bytes());
    fec.extend_from_slice(&base_timestamp.to_be_bytes());
    fec.extend_from_slice(&ssrc.to_be_bytes());
    fec.extend(std::iter::repeat_n(0xA5, shard_len));
    fec
}

fn make_aead_audio_packets(
    key: [u8; 16],
    key_id: u32,
    count: usize,
    payload_len: usize,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};
    let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, key_id);
    let mut plaintexts = Vec::with_capacity(count);
    let mut packets = Vec::with_capacity(count);
    for seq in 0..count {
        let pt: Vec<u8> = (0..payload_len)
            .map(|i| ((seq as u8).wrapping_mul(31)) ^ (i as u8))
            .collect();
        let mut pkt = Vec::new();
        sealer
            .seal_rtp(97, (seq as u32) * 5, &pt, &mut pkt)
            .unwrap();
        plaintexts.push(pt);
        packets.push(pkt);
    }
    (plaintexts, packets)
}

#[test]
fn oos_64_block_deadlock_drains_stalled_head_and_recovers() {
    use rubylight_wire::aead_media::MediaSuite;

    // 1) Non-AEAD: 64 blocks accumulate within wait_us after reordering; once
    // now_us passes wait_us, arriving packets past MAX_FEC_BLOCKS must still drain the stalled
    // head instead of deadlocking forever.
    let make_plain = |seq: u16| {
        let mut p = vec![0x80, 97];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&(u32::from(seq) * 5).to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(&[(seq & 0xFF) as u8; 40]);
        p
    };
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;
    // Sync on block 1 (seq 4..=7), then deliver an old OOS packet (seq 1) to signal reordering.
    for seq in [0u16, 4, 5, 6, 7, 1] {
        rx.receive(&make_plain(seq), 0, &mut |_| {});
    }
    // Head block 2 (seq 8..=11) is missing seq 8; seq 9 holds the head open.
    rx.receive(&make_plain(9), 0, &mut |_| {});
    // Fill remaining 63 slots (blocks 3..=65, seq 12..=263) within wait_us (t = 1_000 us).
    for blk in 0..(queue::MAX_FEC_BLOCKS - 1) {
        let base = 12 + (blk as u16) * 4;
        for off in 0..4u16 {
            rx.receive(&make_plain(base + off), 1_000, &mut |_| {});
        }
    }
    assert_eq!(rx.queue.blocks_len(), queue::MAX_FEC_BLOCKS);

    // Advance past wait_us (30 ms) and send packets for blocks 66..=68; the stalled head must
    // drain immediately and unblock subsequent audio rather than returning Queued forever.
    let mut drained = Vec::new();
    for seq in 268..=279u16 {
        rx.receive(
            &make_plain(seq),
            50_000 + u64::from(seq) * 5_000,
            &mut |out| {
                drained.push(match out {
                    AudioOutput::Packet(p) => Some(p.to_vec()),
                    AudioOutput::Lost => None,
                });
            },
        );
    }
    assert!(
        !drained.is_empty(),
        "stalled 64-block OOS queue must drain once wait_us elapses"
    );
    assert!(
        drained
            .iter()
            .any(|p| p.as_deref() == Some(&[12u8; 40][..])),
        "packets queued behind stalled head must play after head drains"
    );
    assert!(
        rx.queue.blocks_len() < queue::MAX_FEC_BLOCKS,
        "queue must free capacity after draining stalled head"
    );

    // 2) AEAD: 64 authenticated blocks filled at the same timestamp after reordering
    // must force-drain the stalled head when the 65th authenticated block arrives.
    let key = [0x33u8; 16];
    let (pts, pkts) = make_aead_audio_packets(key, 7, (queue::MAX_FEC_BLOCKS + 4) * 4 + 8, 32);
    let mut rx_aead = AudioReceiver::new(config());
    rx_aead.enable_aead(MediaSuite::Aes128Gcm, key, 7);
    rx_aead.packets_to_drop = 0;
    // Sync on block 1 (seq 4..=7), then deliver an authenticated late OOS packet (seq 1) so
    // the queue waits on missing head packets within wait_us.
    for seq in [0usize, 4, 5, 6, 7, 1] {
        rx_aead.receive(&pkts[seq], 0, &mut |_| {});
    }
    // Missing seq 8 at head, then fill 63 more blocks (seq 12..=263) at t = 0.
    rx_aead.receive(&pkts[9], 0, &mut |_| {});
    for pkt in &pkts[12..(12 + (queue::MAX_FEC_BLOCKS - 1) * 4)] {
        rx_aead.receive(pkt, 0, &mut |_| {});
    }
    assert_eq!(rx_aead.queue.blocks_len(), queue::MAX_FEC_BLOCKS);
    let mut aead_out = Vec::new();
    let overflow_base = 12 + (queue::MAX_FEC_BLOCKS - 1) * 4;
    for pkt in &pkts[overflow_base..(overflow_base + 4)] {
        rx_aead.receive(pkt, 0, &mut |out| {
            aead_out.push(match out {
                AudioOutput::Packet(p) => Some(p.to_vec()),
                AudioOutput::Lost => None,
            });
        });
    }
    assert!(
        aead_out
            .iter()
            .any(|p| p.as_deref() == Some(pts[12].as_slice())),
        "AEAD 64-block queue must drain stalled head and play buffered blocks"
    );
}

#[test]
fn aead_spoofed_far_future_fec_cannot_blackout_audio() {
    use rubylight_wire::aead_media::MediaSuite;

    let key = [0x51u8; 16];
    let (pts, pkts) = make_aead_audio_packets(key, 11, 20, 40);
    let shard_len = pkts[0].len() - 12;

    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 11);
    rx.packets_to_drop = 0;

    // Sync and finish block 1 (seq 4..=7); queue now expects seq 8 with empty blocks.
    let played1 = run(
        &mut rx,
        &[
            pkts[0].clone(),
            pkts[4].clone(),
            pkts[5].clone(),
            pkts[6].clone(),
            pkts[7].clone(),
        ],
    );
    assert_eq!(played1.len(), 4);

    // Inject spoofed +32764 far-future FEC packet (would previously advance next_rtp_seq by
    // 32764 and cause a 2.7-minute audio blackout), plus consecutive spoofed FEC blocks
    // (verifying unauthenticated FEC cannot force discontinuity to advance next_rtp_seq).
    let spoof_far = make_spoofed_fec(0, 8u16.wrapping_add(32764), 0, 0, shard_len);
    let spoof_20 = make_spoofed_fec(0, 20, 20 * 5, 0, shard_len);
    let spoof_24 = make_spoofed_fec(0, 24, 24 * 5, 0, shard_len);
    let spoof_out = run(&mut rx, &[spoof_far, spoof_20, spoof_24]);
    assert!(
        spoof_out.is_empty(),
        "unauthenticated FEC packets must not emit Lost or advance playback"
    );

    // Genuine AEAD audio packets for blocks 2..=3 (seq 8..=15) must play completely intact.
    let played2 = run(&mut rx, &pkts[8..16]);
    assert_eq!(
        played2,
        pts[8..16].iter().cloned().map(Some).collect::<Vec<_>>()
    );
}

#[test]
fn aead_spoofed_bogus_metadata_fec_preallocation_is_overwritten_by_authenticated_audio() {
    use rubylight_wire::aead_media::MediaSuite;

    let key = [0x61u8; 16];
    let (pts, pkts) = make_aead_audio_packets(key, 13, 20, 40);
    let shard_len = pkts[0].len() - 12;

    // Build genuine RS parity shard 0 for block 4 (seq 16..=19).
    let rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();
    let mut shards: Vec<Vec<u8>> = (16..20).map(|i| pkts[i][12..].to_vec()).collect();
    shards.push(vec![0; shard_len]);
    shards.push(vec![0; shard_len]);
    let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
    rs.encode(&mut refs, shard_len).unwrap();
    let mut real_fec16 = vec![0x80, 127];
    real_fec16.extend_from_slice(&20u16.to_be_bytes());
    real_fec16.extend_from_slice(&[0; 8]);
    real_fec16.push(0);
    real_fec16.push(97);
    real_fec16.extend_from_slice(&16u16.to_be_bytes());
    real_fec16.extend_from_slice(&(16u32 * 5).to_be_bytes());
    real_fec16.extend_from_slice(&0u32.to_be_bytes());
    real_fec16.extend_from_slice(&shards[4]);

    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 13);
    rx.packets_to_drop = 0;

    // Sync and finish block 1 (seq 4..=7).
    let _ = run(
        &mut rx,
        &[
            pkts[0].clone(),
            pkts[4].clone(),
            pkts[5].clone(),
            pkts[6].clone(),
            pkts[7].clone(),
        ],
    );

    // Pre-allocate upcoming blocks 2, 3, and 4 with bogus FEC metadata:
    // - base_seq 8: wrong block_size (shard_len + 16)
    // - base_seq 12: wrong ssrc (0xDEAD_BEEF)
    // - base_seq 16: wrong base_timestamp (0x1234_5678)
    let bad_size_fec = make_spoofed_fec(0, 8, 8 * 5, 0, shard_len + 16);
    let bad_ssrc_fec = make_spoofed_fec(0, 12, 12 * 5, 0xDEAD_BEEF, shard_len);
    let bad_ts_fec = make_spoofed_fec(0, 16, 0x1234_5678, 0, shard_len);
    assert!(run(&mut rx, &[bad_size_fec, bad_ssrc_fec, bad_ts_fec]).is_empty());

    // Genuine authenticated audio for blocks 2..=3 plays cleanly; block 4 loses seq 17 and
    // recovers it via genuine parity shard (which only passes AEAD AAD if the bogus timestamp
    // and spoofed shard were discarded on overwrite).
    let mut input = pkts[8..16].to_vec();
    input.push(pkts[16].clone());
    input.push(pkts[18].clone());
    input.push(pkts[19].clone());
    input.push(real_fec16);

    let played = run(&mut rx, &input);
    assert_eq!(
        played,
        pts[8..20].iter().cloned().map(Some).collect::<Vec<_>>()
    );
    assert_eq!(rx.stats().packet_count_fec_recovered, 1);
    assert_eq!(rx.stats().decrypt_failures, 0);
}

#[test]
fn aead_64_packet_fec_flood_is_capped_and_preserves_audio() {
    use rubylight_wire::aead_media::MediaSuite;

    let key = [0x71u8; 16];
    let (pts, pkts) = make_aead_audio_packets(key, 17, 16, 40);
    let shard_len = pkts[0].len() - 12;

    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 17);
    rx.packets_to_drop = 0;

    // Sync and finish block 1 (seq 4..=7).
    let _ = run(
        &mut rx,
        &[
            pkts[0].clone(),
            pkts[4].clone(),
            pkts[5].clone(),
            pkts[6].clone(),
            pkts[7].clone(),
        ],
    );

    // Flood 64 distinct spoofed FEC blocks under AEAD.
    for i in 0..queue::MAX_FEC_BLOCKS {
        let base_seq = 100u16.wrapping_add((i as u16) * 4);
        let spoof = make_spoofed_fec(0, base_seq, u32::from(base_seq) * 5, 0, shard_len);
        assert!(run(&mut rx, &[spoof]).is_empty());
    }
    assert!(
        rx.queue.blocks_len() <= queue::MAX_AEAD_FEC_ONLY_BLOCKS,
        "FEC-only blocks must stay capped at {}, got {}",
        queue::MAX_AEAD_FEC_ONLY_BLOCKS,
        rx.queue.blocks_len()
    );

    // Genuine authenticated audio for blocks 2..=3 plays uninterrupted.
    let played = run(&mut rx, &pkts[8..16]);
    assert_eq!(
        played,
        pts[8..16].iter().cloned().map(Some).collect::<Vec<_>>()
    );
}

#[test]
fn aead_chunked_dolby_parity_before_data_recovers_missing_chunk() {
    use rubylight_protocol::audio_ext::{
        CHUNK_BYTES, CHUNK_PAYLOAD_BYTES, ChunkHeader, chunks_for,
    };
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};

    let key = [0x81u8; 16];
    let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, 19);
    // Six 384 kbit/s AC3 frames (1536 bytes each -> 2 chunks per 32 ms frame sharing one RTP
    // timestamp), so shard 1's timestamp does not step by `packet_duration_ms` from shard 0.
    let mut packets = Vec::with_capacity(12);
    let mut frames_in = Vec::with_capacity(6);
    for frame_idx in 0..6u32 {
        let mut frame: Vec<u8> = (0..1536u32)
            .map(|i| ((frame_idx as u8).wrapping_mul(17)) ^ ((i % 251) as u8))
            .collect();
        // 48 kHz (fscod = 0), 384 kbit/s (frmsizecod = 28 -> AC3_KBPS[14] * 4 = 1536 bytes), AC3 bsid = 8.
        frame[..6].copy_from_slice(&[0x0B, 0x77, 0, 0, 28, 8 << 3]);
        let count = chunks_for(frame.len());
        assert_eq!(count, 2, "384 kbit/s AC3 frame splits into two chunks");
        let ts = frame_idx * 32;
        for (part, piece) in frame.chunks(CHUNK_BYTES).enumerate() {
            let header = ChunkHeader {
                first: part == 0,
                last: part + 1 == count,
                frame_index: frame_idx as u16,
            };
            let mut chunk = header.encode().to_vec();
            chunk.extend_from_slice(piece);
            chunk.resize(CHUNK_PAYLOAD_BYTES, 0);
            let mut pkt = Vec::new();
            sealer.seal_rtp(97, ts, &chunk, &mut pkt).unwrap();
            packets.push(pkt);
        }
        frames_in.push(frame);
    }
    let shard_len = packets[0].len() - 12;

    // Build genuine RS parity shard 0 for block 2 (seq 8..=11, base_timestamp = ts of seq 8 = 128).
    let rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();
    let mut shards: Vec<Vec<u8>> = (8..12).map(|i| packets[i][12..].to_vec()).collect();
    shards.push(vec![0; shard_len]);
    shards.push(vec![0; shard_len]);
    let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
    rs.encode(&mut refs, shard_len).unwrap();
    let base_ts = u32::from_be_bytes(packets[8][4..8].try_into().unwrap());
    let mut fec8 = vec![0x80, 127];
    fec8.extend_from_slice(&12u16.to_be_bytes());
    fec8.extend_from_slice(&[0; 8]);
    fec8.push(0);
    fec8.push(97);
    fec8.extend_from_slice(&8u16.to_be_bytes());
    fec8.extend_from_slice(&base_ts.to_be_bytes());
    fec8.extend_from_slice(&0u32.to_be_bytes());
    fec8.extend_from_slice(&shards[4]);

    let mut rx = AudioReceiver::new(AudioConfig {
        packet_duration_ms: 32,
        ..config()
    });
    rx.assemble_frames();
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 19);
    rx.packets_to_drop = 0;

    // Sync on seq 0 and complete block 1 (seq 4..=7).
    let _ = run(
        &mut rx,
        &[
            packets[0].clone(),
            packets[4].clone(),
            packets[5].clone(),
            packets[6].clone(),
            packets[7].clone(),
        ],
    );

    // Deliver parity BEFORE data for block 2 with seq 8 lost; seq 9 shares seq 8's timestamp
    // (128), so naive `seq 9 ts - 32` would disagree with `fec8`'s `base_timestamp`.
    let played = run(
        &mut rx,
        &[
            fec8,
            packets[9].clone(),
            packets[10].clone(),
            packets[11].clone(),
        ],
    );
    assert_eq!(
        played,
        vec![Some(frames_in[4].clone()), Some(frames_in[5].clone())]
    );
    assert_eq!(rx.stats().packet_count_fec_recovered, 1);
    assert_eq!(rx.stats().decrypt_failures, 0);
}

#[test]
fn aead_far_future_spoofed_fec_cannot_pin_fec_only_slots() {
    use rubylight_wire::aead_media::MediaSuite;

    let key = [0x91u8; 16];
    let (pts, pkts) = make_aead_audio_packets(key, 23, 12, 40);
    let shard_len = pkts[0].len() - 12;

    // Build genuine RS parity shard 0 for block 2 (seq 8..=11).
    let rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();
    let mut shards: Vec<Vec<u8>> = (8..12).map(|i| pkts[i][12..].to_vec()).collect();
    shards.push(vec![0; shard_len]);
    shards.push(vec![0; shard_len]);
    let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
    rs.encode(&mut refs, shard_len).unwrap();
    let mut real_fec8 = vec![0x80, 127];
    real_fec8.extend_from_slice(&12u16.to_be_bytes());
    real_fec8.extend_from_slice(&[0; 8]);
    real_fec8.push(0);
    real_fec8.push(97);
    real_fec8.extend_from_slice(&8u16.to_be_bytes());
    real_fec8.extend_from_slice(&(8u32 * 5).to_be_bytes());
    real_fec8.extend_from_slice(&0u32.to_be_bytes());
    real_fec8.extend_from_slice(&shards[4]);

    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 23);
    rx.packets_to_drop = 0;

    // Sync and finish block 1 (seq 4..=7); `oldest` is now 8.
    let _ = run(
        &mut rx,
        &[
            pkts[0].clone(),
            pkts[4].clone(),
            pkts[5].clone(),
            pkts[6].clone(),
            pkts[7].clone(),
        ],
    );

    // Send 4 spoofed far-future FEC packets exceeding the lookahead window.
    let far_start = 8u16.wrapping_add(queue::MAX_AEAD_FEC_LOOKAHEAD_SEQS + 4);
    for i in 0..queue::MAX_AEAD_FEC_ONLY_BLOCKS {
        let base_seq = far_start.wrapping_add((i as u16) * 4);
        let spoof = make_spoofed_fec(0, base_seq, u32::from(base_seq) * 5, 0, shard_len);
        assert!(run(&mut rx, &[spoof]).is_empty());
    }
    assert_eq!(
        rx.queue.blocks_len(),
        0,
        "far-future unauthenticated FEC packets must not allocate or pin AEAD FEC-only slots"
    );

    // Genuine parity-before-data recovery for block 2 must still succeed immediately.
    let played = run(
        &mut rx,
        &[
            real_fec8,
            pkts[9].clone(),
            pkts[10].clone(),
            pkts[11].clone(),
        ],
    );
    assert_eq!(
        played,
        pts[8..12].iter().cloned().map(Some).collect::<Vec<_>>()
    );
    assert_eq!(rx.stats().packet_count_fec_recovered, 1);
    assert_eq!(rx.stats().decrypt_failures, 0);
}

/// Plays data packets with these sequence numbers, `step_us` apart from `start_us` on. Each one's
/// payload is its number.
fn play_from(
    rx: &mut AudioReceiver,
    seqs: impl Iterator<Item = u16>,
    start_us: u64,
    step_us: u64,
) -> Vec<Option<u16>> {
    let mut played = Vec::new();
    for (at, seq) in seqs.enumerate() {
        let mut p = vec![0x80, 97];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&[0; 8]);
        p.extend_from_slice(&seq.to_be_bytes());
        rx.receive(&p, start_us + at as u64 * step_us, &mut |out| {
            played.push(match out {
                AudioOutput::Packet(p) => Some(u16::from_be_bytes([p[0], p[1]])),
                AudioOutput::Lost => None,
            })
        });
    }
    played
}

#[test]
fn sound_returns_after_an_outage_past_half_the_sequence_range() {
    let one_ms = || {
        let mut rx = AudioReceiver::new(AudioConfig {
            packet_duration_ms: 1,
            encryption: None,
        });
        rx.packets_to_drop = 0;
        assert_eq!(play_from(&mut rx, 0..40, 0, 1000).last(), Some(&Some(39)));
        rx
    };
    // 40 s of 1 ms packets lost: the new numbers look older than the queue.
    let mut rx = one_ms();
    let played = play_from(&mut rx, 40_040..40_140, 40_040_000, 1000);
    assert_eq!(played.first(), Some(&Some(40_056)));
    assert_eq!(played.last(), Some(&Some(40_139)));
    assert!(played.iter().all(Option::is_some));

    // The access point first hands over what it held from the start of the outage.
    let mut rx = one_ms();
    assert_eq!(play_from(&mut rx, 40..48, 40_000_000, 10).len(), 8);
    let played = play_from(&mut rx, 40_040..41_040, 40_040_000, 1000);
    assert!(played.len() > 500, "{}", played.len());
    assert_eq!(played.last(), Some(&Some(41_039)));

    // The shorter outage was never a problem, and has no wait.
    let mut rx = one_ms();
    let played = play_from(&mut rx, 20_040..20_048, 20_040_000, 1000);
    assert_eq!(played.last(), Some(&Some(20_047)));
}

#[test]
fn one_sequence_number_far_ahead_does_not_stop_the_sound() {
    // In every place of a block, with the audio thread's timed releases in between, and with a
    // packet lost afterwards.
    for ahead in [400, 5_000, 30_000, 32_767] {
        for place in 0..4 {
            let mut rx = AudioReceiver::new(config());
            rx.packets_to_drop = 0;
            let mut played = Vec::new();
            for seq in 0..1_000u16 {
                let now = u64::from(seq) * 5_000;
                if rx.deadline_us().is_some_and(|due| due <= now) {
                    rx.expire(now, &mut |out| {
                        assert!(matches!(out, AudioOutput::Lost), "{ahead} {place}");
                        played.push(None);
                    });
                }
                if seq == 200 + place {
                    played.extend(play_from(&mut rx, seq + ahead..seq + ahead + 1, now, 0));
                }
                played.extend(play_from(&mut rx, seq..seq + 1, now, 0));
            }
            let expected: Vec<_> = (4..1_000).map(Some).collect();
            assert!(
                played == expected,
                "{ahead} {place}: {} of 996",
                played.len()
            );
        }
    }
}

#[test]
fn parity_far_ahead_does_not_stop_the_sound() {
    let packets = stream(400, 60);
    let mut stray = packets.iter().find(|p| p[1] == 127).unwrap().clone();
    stray[14..16].copy_from_slice(&8_000u16.to_be_bytes());
    let mut rx = AudioReceiver::new(AudioConfig {
        encryption: None,
        ..config()
    });
    rx.packets_to_drop = 0;
    let mut played = 0;
    for (n, packet) in packets.iter().enumerate() {
        let now = n as u64 * 3_300;
        if rx.deadline_us().is_some_and(|due| due <= now) {
            rx.expire(now, &mut |_| panic!("gave a packet up"));
        }
        rx.receive(packet, now, &mut |out| {
            assert!(matches!(out, AudioOutput::Packet(_)), "{n}");
            played += 1;
        });
        if n == 200 {
            rx.receive(&stray, now, &mut |_| panic!("played too early"));
        }
    }
    assert_eq!(played, 396);
}

#[test]
fn sound_goes_on_after_an_outage_the_clock_did_not_see() {
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;
    play_from(&mut rx, 0..400, 0, 5_000);
    let played = play_from(&mut rx, 6_400..6_500, 2_000_000, 5_000);
    let first = played.iter().flatten().next();
    assert!(first.is_some_and(|&seq| seq <= 6_404), "{played:?}");
    assert_eq!(played.last(), Some(&Some(6_499)));
}

/// After losses the PC sends each packet again with the next one, and Wi-Fi swaps some.
#[test]
fn sound_goes_on_after_such_an_outage_with_repeated_and_swapped_packets() {
    let repeated: Vec<u16> = (6_400..6_500).flat_map(|seq| [seq, seq - 1]).collect();
    let swapped: Vec<u16> = (6_400..6_500).map(|seq| seq ^ 1).collect();
    for (seqs, step_us) in [(repeated, 2_500), (swapped, 5_000)] {
        let mut rx = AudioReceiver::new(config());
        rx.packets_to_drop = 0;
        play_from(&mut rx, 0..400, 0, 5_000);
        let played = play_from(&mut rx, seqs.into_iter(), 2_000_000, step_us);
        let first = played.iter().flatten().next();
        assert!(first.is_some_and(|&seq| seq <= 6_408), "{played:?}");
        assert_eq!(played.last(), Some(&Some(6_499)));
    }
}

/// 5.1 sends three packets per 32 ms frame, 7.1 four.
#[test]
fn dolby_goes_on_after_a_long_outage() {
    for chunks in [3u64, 4] {
        for seconds in [5, 10, 60] {
            let step_us = 32_000 / chunks;
            let next = 400 + (seconds * 1_000_000 / step_us) as u16 / 4 * 4;
            let mut rx = AudioReceiver::new(AudioConfig {
                packet_duration_ms: 32,
                ..config()
            });
            rx.queue.frames_in_chunks();
            rx.packets_to_drop = 0;
            play_from(&mut rx, 0..400, 0, step_us);
            let back_us = u64::from(next) * step_us;
            let repeated = (next..next + 100).flat_map(|seq| [seq, seq - 1]);
            let played = play_from(&mut rx, repeated, back_us, step_us / 2);
            let first = played.iter().flatten().next();
            assert_eq!(first, Some(&next), "{chunks} packets, {seconds} s");
            assert_eq!(played.last(), Some(&Some(next + 99)));
        }
    }
}

#[test]
fn late_packets_do_not_restart_the_queue() {
    let mut rx = AudioReceiver::new(config());
    rx.packets_to_drop = 0;
    play_from(&mut rx, 0..400, 0, 5000);
    // A burst of old packets between two current ones, and single ones for longer than the wait.
    assert!(play_from(&mut rx, 100..200, 2_000_000, 10).is_empty());
    assert_eq!(play_from(&mut rx, 400..401, 2_002_000, 0), [Some(400)]);
    for i in 0..200u16 {
        let at = 2_010_000 + u64::from(i) * 5000;
        assert!(play_from(&mut rx, 200 + i / 2..201 + i / 2, at, 0).is_empty());
        assert_eq!(play_from(&mut rx, 401 + i..402 + i, at, 0), [Some(401 + i)]);
    }
}

#[test]
fn sound_returns_after_a_long_outage_under_aead() {
    use rubylight_wire::aead_media::MediaSuite;

    let key = [0x44u8; 16];
    let (pts, pkts) = make_aead_audio_packets(key, 3, 40_100, 8);
    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 3);
    rx.packets_to_drop = 0;
    run(&mut rx, &pkts[..40]);
    let mut played = Vec::new();
    for (seq, packet) in pkts.iter().enumerate().skip(40_000) {
        rx.receive(packet, seq as u64 * 5000, &mut |out| {
            if let AudioOutput::Packet(p) = out {
                played.push(p.to_vec());
            }
        });
    }
    assert_eq!(played, pts[40_016..].to_vec());
    assert_eq!(rx.stats().decrypt_failures, 0);
}

#[test]
#[ignore = "release microbenchmark"]
fn bench_audio_receive() {
    use std::hint::black_box;
    use std::time::Instant;

    for size in [120, 960] {
        let packets = stream(2148, size);
        for (case, order) in [
            ("ordered", &[0, 1, 2, 3, 4, 5][..]),
            ("reordered", &[1, 0, 3, 2, 4, 5]),
            ("repair", &[0, 2, 3, 4, 5]),
        ] {
            let mut times = Vec::new();
            for _ in 0..15 {
                let mut elapsed = std::time::Duration::ZERO;
                for _ in 0..100 {
                    let mut rx = AudioReceiver::new(config());
                    for packet in &packets[..150] {
                        rx.receive(packet, 0, &mut |_| unreachable!());
                    }
                    let mut count = 0;
                    let start = Instant::now();
                    for block in packets[150..].as_chunks::<6>().0 {
                        for &i in order {
                            rx.receive(black_box(&block[i]), 0, &mut |output| {
                                let AudioOutput::Packet(bytes) = output else {
                                    panic!()
                                };
                                black_box(bytes);
                                count += 1;
                            });
                        }
                    }
                    elapsed += start.elapsed();
                    assert_eq!(count, 2048);
                }
                times.push(elapsed.as_nanos() as f64 / 204800.0);
            }
            times.sort_by(f64::total_cmp);
            eprintln!("{case} {size} bytes {:.2} ns/audio packet", times[7]);
        }
    }
}

#[test]
fn every_four_shard_arrival_order_drains_exact_bytes_across_reused_blocks() {
    use rubylight_wire::aead_media::MediaSuite;

    // All 6P4 orders include both parity rows, either alone, and no loss.
    const BLOCKS: usize = 6 * 5 * 4 * 3;
    let key = [0x42; 16];
    let (plain, sealed) = make_aead_audio_packets(key, 7, (BLOCKS + 1) * 4, 120);
    for encrypted in [false, true] {
        let mut rx = AudioReceiver::new(config());
        rx.packets_to_drop = 0;
        let packets = if encrypted {
            rx.enable_aead(MediaSuite::Aes128Gcm, key, 7);
            stream_of(sealed.iter().map(|packet| packet[12..].to_vec()).collect())
        } else {
            stream_of(plain.clone())
        };
        rx.receive(&packets[0], 0, &mut |_| unreachable!());
        let mut recovered = 0;
        let mut block = 1;
        for n in 0..6_usize.pow(4) {
            let order = [n / 216, n / 36 % 6, n / 6 % 6, n % 6];
            if order
                .iter()
                .enumerate()
                .any(|(i, v)| order[..i].contains(v))
            {
                continue;
            }
            let mut next = block * 4;
            for shard in order {
                recovered += u32::from(shard >= 4);
                rx.receive(&packets[block * 6 + shard], 0, &mut |output| {
                    assert_eq!(output, AudioOutput::Packet(&plain[next]), "{order:?}");
                    next += 1;
                });
            }
            block += 1;
            assert_eq!(next, block * 4, "{order:?}");
        }
        assert_eq!(block, BLOCKS + 1);
        assert_eq!(rx.stats().packet_count_fec_recovered, recovered);
        assert_eq!(rx.stats().decrypt_failures, 0);
    }
}

#[test]
fn redundancy_does_not_buy_a_wait_but_a_late_original_does() {
    for ms in [5, 32] {
        let packets = stream(28, 40);
        let data = |seq: usize| &packets[seq + 2 * (seq / 4)];
        let mut rx = AudioReceiver::new(AudioConfig {
            packet_duration_ms: ms,
            ..config()
        });
        rx.packets_to_drop = 0;
        for seq in [0, 4, 5, 4, 6, 5, 7, 6, 8, 7] {
            rx.receive(data(seq), 0, &mut |_| {});
        }
        assert_eq!(rx.stats().packet_count_oos, 0);
        let mut lost = 0;
        rx.receive(data(12), 1_000, &mut |out| {
            lost += usize::from(matches!(out, AudioOutput::Lost))
        });
        assert_eq!(lost, 3);
        // The real last shard of the missing block arrives late. Keep the next
        // gap open for reordering, even if no more datagrams wake the thread.
        for seq in [11, 13, 15, 16] {
            rx.receive(data(seq), 2_000, &mut |_| {});
        }
        assert_eq!(rx.stats().packet_count_oos, 1);
        let due = if ms == 32 { 12_000 } else { 31_000 };
        assert_eq!(rx.deadline_us(), Some(due));
        rx.expire(due - 1, &mut |_| panic!("early release"));
        let mut played = Vec::new();
        rx.expire(due, &mut |out| {
            played.push(matches!(out, AudioOutput::Packet(_)))
        });
        assert_eq!(played, [false, true, true]);
        assert_eq!(rx.deadline_us(), None);
        // Open a *fresh* gap after five clean seconds. Its own block
        // deadline is still far away, but the reorder evidence has expired.
        for seq in 17..=20 {
            rx.receive(data(seq), 5_003_000, &mut |_| {});
        }
        rx.receive(data(24), 5_004_000, &mut |_| {});
        assert_eq!(rx.stats().packet_count_fec_failed, 3);
    }
}

#[test]
fn reordered_authenticated_audio_can_still_fill_the_gap_before_expiry() {
    use rubylight_wire::aead_media::MediaSuite;

    let key = [0x57; 16];
    let (plain, packets) = make_aead_audio_packets(key, 9, 20, 40);
    let mut rx = AudioReceiver::new(config());
    rx.enable_aead(MediaSuite::Aes128Gcm, key, 9);
    rx.packets_to_drop = 0;
    for seq in [0, 4, 5, 6, 7, 1, 8, 9, 10] {
        rx.receive(&packets[seq], 1_000, &mut |_| {});
    }
    let parity = make_spoofed_fec(0, 12, 60, 0, packets[0].len() - 12);
    rx.receive(&parity, 2_000, &mut |_| panic!("untrusted deadline"));
    assert_eq!(rx.deadline_us(), None);
    rx.receive(&packets[12], 6_000, &mut |_| panic!("did not wait"));
    assert_eq!(rx.deadline_us(), Some(31_000));
    let mut played = Vec::new();
    rx.receive(&packets[11], 30_999, &mut |out| match out {
        AudioOutput::Packet(p) => played.push(p.to_vec()),
        AudioOutput::Lost => panic!("late packet was in time"),
    });
    assert_eq!(played, plain[11..=12]);
    assert_eq!(rx.deadline_us(), None);
}

#[test]
fn late_dolby_arrives_before_the_burst_deadline_in_both_formats() {
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};

    let frames = ac3_640_frames();
    for chunks in [false, true] {
        let data = if chunks {
            ac3_chunks(&frames)
        } else {
            [frames.clone(), frames.clone()].concat()
        };
        for encrypted in [false, true] {
            let key = [0x52; 16];
            let mut rx = AudioReceiver::new(AudioConfig {
                packet_duration_ms: 32,
                ..config()
            });
            if chunks {
                rx.assemble_frames();
            } else {
                rx.unchunked_frames();
            }
            rx.packets_to_drop = 0;
            let packets: Vec<_> = if encrypted {
                rx.enable_aead(MediaSuite::Aes128Gcm, key, 9);
                let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, 9);
                data.iter()
                    .enumerate()
                    .map(|(seq, bytes)| {
                        let mut packet = Vec::new();
                        sealer
                            .seal_rtp(97, seq as u32 * 5, bytes, &mut packet)
                            .unwrap();
                        packet
                    })
                    .collect()
            } else {
                stream_of(data.clone())
                    .into_iter()
                    .filter(|p| p[1] == 97)
                    .collect()
            };
            for seq in [0, 4, 5, 6, 7, 1, 8, 9, 10] {
                rx.receive(&packets[seq], 1_000, &mut |_| {});
            }
            rx.receive(&packets[12], 33_000, &mut |_| panic!("skipped the gap"));
            assert_eq!(rx.deadline_us(), Some(43_000));
            let mut played = Vec::new();
            rx.receive(&packets[11], 42_999, &mut |out| match out {
                AudioOutput::Packet(p) => played.push(p.to_vec()),
                AudioOutput::Lost => panic!("late packet was in time"),
            });
            assert_eq!(played, if chunks { &frames[3..4] } else { &frames[3..5] });
            assert_eq!(rx.deadline_us(), None);
        }
    }
}
