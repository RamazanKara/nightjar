use super::*;
use rubylight_protocol::pyrowave::early::{EarlyPush, Finish};
use rubylight_protocol::pyrowave::{
    PACKET_CONTIGUOUS, PACKET_FRAME_START, PACKET_RECORD_START, Records,
};

/// A records frame of `count` records as (flags, payload) packets: the 16-byte prefix with the
/// sequence header, then one 16-byte record per packet, every packet padded to `size` bytes.
fn records_frame(count: u32, size: usize) -> Vec<(u32, Vec<u8>)> {
    let word = |bytes: &mut Vec<u8>, value: u32| bytes.extend_from_slice(&value.to_le_bytes());
    let mut packets = Vec::new();
    let mut first = vec![1, 0, 0, 0, 16, 0, 0, 0];
    word(&mut first, 0x8000_0000 | (1 << 28) | 63 | (63 << 14));
    word(&mut first, count);
    packets.push(first);
    for index in 0..count {
        let mut packet = Vec::new();
        word(&mut packet, (1 << 28) | (4 << 16));
        word(&mut packet, index << 8);
        word(&mut packet, index);
        word(&mut packet, !index);
        packets.push(packet);
    }
    let last = packets.len() - 1;
    packets
        .into_iter()
        .enumerate()
        .map(|(i, mut payload)| {
            if i != last && payload.len() < size {
                // A padding block: its marker, then the words after its 8 bytes.
                let words = ((size - payload.len() - 8) / 4) as u32;
                word(&mut payload, u32::MAX);
                word(&mut payload, words);
                payload.resize(size, 0);
            }
            let mut flags = PACKET_RECORD_START;
            if i == 0 {
                flags |= PACKET_FRAME_START;
            } else {
                flags |= PACKET_CONTIGUOUS;
            }
            if i == last {
                flags |= PACKET_FRAME_END;
            }
            (flags, payload)
        })
        .collect()
}

fn envelope(packets: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 4];
    for (flags, payload) in packets {
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

fn buffer(kind: BufferType, range: std::ops::Range<usize>) -> FrameBuffer {
    FrameBuffer { kind, range }
}

#[test]
fn pyrowave_hands_off_in_place_by_default_and_mediacodec_only_when_asked() {
    use nightjar_core::sdp::{
        VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_H265, VIDEO_FORMAT_PYROWAVE,
        VIDEO_FORMAT_PYROWAVE_MAIN10_444,
    };
    assert!(direct_hand_off(
        VIDEO_FORMAT_PYROWAVE_MAIN10_444,
        "",
        "",
        false
    ));
    // Unset properties read as empty.
    assert!(direct_hand_off(VIDEO_FORMAT_PYROWAVE, "", "", false));
    assert!(!direct_hand_off(VIDEO_FORMAT_PYROWAVE, "0", "1", true));
    assert!(!direct_hand_off(VIDEO_FORMAT_H265, "", "", false));
    assert!(!direct_hand_off(VIDEO_FORMAT_AV1_MAIN8, "1", "0", false));
    assert!(direct_hand_off(VIDEO_FORMAT_H265, "0", "1", false));
    assert!(direct_hand_off(VIDEO_FORMAT_AV1_MAIN8, "", "1", false));
}

#[test]
fn the_codec_direct_setting_holds_unless_the_property_is_set() {
    use nightjar_core::sdp::{VIDEO_FORMAT_H265, VIDEO_FORMAT_PYROWAVE};
    assert!(direct_hand_off(VIDEO_FORMAT_H265, "", "", true));
    assert!(direct_hand_off(VIDEO_FORMAT_H265, "", "other", true));
    assert!(!direct_hand_off(VIDEO_FORMAT_H265, "", "0", true));
    assert!(direct_hand_off(VIDEO_FORMAT_H265, "", "1", false));
    // PyroWave has its own switch; the MediaCodec setting does not reach it.
    assert!(!direct_hand_off(VIDEO_FORMAT_PYROWAVE, "0", "", true));
}

#[test]
fn the_frame_array_grows_by_half_so_creeping_frames_rarely_make_a_new_one() {
    assert_eq!(
        grown_capacity(1000, 0),
        1000,
        "the first array is the frame's size"
    );
    assert_eq!(
        grown_capacity(1001, 1000),
        1500,
        "a slightly larger frame gets room to grow"
    );
    assert_eq!(
        grown_capacity(4000, 1000),
        4000,
        "a much larger one its own size"
    );
    assert_eq!(
        grown_capacity(usize::MAX, 1000),
        i32::MAX as usize,
        "never past a Java array's size"
    );
    // Frames creeping up by 1 % from 100 KB to 1 MB: an array each time before, a few now.
    let (mut capacity, mut made, mut needed) = (0usize, 0, 100_000f64);
    while needed < 1_000_000.0 {
        if needed as usize > capacity {
            capacity = grown_capacity(needed as usize, capacity);
            made += 1;
        }
        needed *= 1.01;
    }
    assert!(made <= 8, "{made} arrays");
}

#[test]
fn only_picture_data_in_one_piece_goes_in_place() {
    use BufferType::{PicData, Pps, Sps, Vps};
    // A PyroWave or AV1 frame: one picture buffer, the whole frame.
    assert_eq!(contiguous_picture(&[buffer(PicData, 0..900)]), Some(0..900));
    // An HEVC key frame: parameter sets first, then picture slices back to back.
    let idr = [
        buffer(Vps, 0..24),
        buffer(Sps, 24..64),
        buffer(Pps, 64..72),
        buffer(PicData, 72..500),
        buffer(PicData, 500..1200),
    ];
    assert_eq!(contiguous_picture(&idr), Some(72..1200));
    // With its picture in place the array only carries the largest parameter set.
    assert_eq!(array_bytes(&idr, 1200, true), 40);
    assert_eq!(array_bytes(&idr, 1200, false), 1200);
    assert_eq!(array_bytes(&[buffer(PicData, 0..900)], 900, true), 0);
    // Picture data split by a parameter set keeps the array, which joins it.
    let split = [
        buffer(PicData, 0..100),
        buffer(Sps, 100..120),
        buffer(PicData, 120..300),
    ];
    assert_eq!(contiguous_picture(&split), None);
    // No picture data, or none of it, has nothing to hand over.
    assert_eq!(contiguous_picture(&[buffer(Sps, 0..20)]), None);
    assert_eq!(contiguous_picture(&[buffer(PicData, 40..40)]), None);
}

#[test]
fn inspect_frame_summarizes_layout_and_coalesces_picdata_runs() {
    use BufferType::{PicData, Pps, Sps, Vps};

    // Common direct P-frame: contiguous picture data, no parameter sets, zero array needed.
    let p_frame = [
        buffer(PicData, 0..1400),
        buffer(PicData, 1400..2800),
        buffer(PicData, 2800..3500),
    ];
    assert_eq!(
        inspect_frame(&p_frame, 3500, true),
        FrameLayout {
            picture: Some(0..3500),
            needed: 0,
            has_param_sets: false,
        }
    );
    assert_eq!(
        inspect_frame(&p_frame, 3500, false),
        FrameLayout {
            picture: None,
            needed: 3500,
            has_param_sets: false,
        }
    );

    // Key frame: parameter sets + contiguous picture data.
    let idr = [
        buffer(Vps, 0..24),
        buffer(Sps, 24..64),
        buffer(Pps, 64..72),
        buffer(PicData, 72..500),
        buffer(PicData, 500..1200),
    ];
    assert_eq!(
        inspect_frame(&idr, 1200, true),
        FrameLayout {
            picture: Some(72..1200),
            needed: 40,
            has_param_sets: true,
        }
    );

    // Split picture data falls back to array copy and coalesces each contiguous run.
    let split = [
        buffer(PicData, 0..100),
        buffer(PicData, 100..250),
        buffer(Sps, 250..270),
        buffer(PicData, 270..400),
        buffer(PicData, 400..400),
        buffer(PicData, 400..650),
    ];
    assert_eq!(
        inspect_frame(&split, 650, true),
        FrameLayout {
            picture: None,
            needed: 650,
            has_param_sets: true,
        }
    );
    let mut runs = Vec::new();
    for_each_picdata_run::<()>(&p_frame, |r| {
        runs.push(r);
        Ok(())
    })
    .unwrap();
    assert_eq!(runs, vec![0..3500]);

    runs.clear();
    for_each_picdata_run::<()>(&split, |r| {
        runs.push(r);
        Ok(())
    })
    .unwrap();
    assert_eq!(runs, vec![0..250, 270..650]);
}

#[test]
fn early_push_finishes_a_frame_handed_over_in_place() {
    // The in-place picture of a records frame is its envelope, byte for byte, so early push
    // finishes it as it did the array's copy.
    let packets = records_frame(40, 1400);
    let data = envelope(&packets);
    let picture = contiguous_picture(&[buffer(BufferType::PicData, 0..data.len())]).unwrap();
    let mut records = Records::default();
    let mut early = EarlyPush::default();
    let mut batch = ChunkScratch::default();
    for (i, (flags, payload)) in packets.iter().enumerate() {
        if batch.push(i == 0, *flags, payload) {
            early.chunks(&mut records, &batch.bytes, batch.first, |_| true);
            batch.clear();
        }
    }
    assert_eq!(
        early.finish(&mut records, &data[picture], |_| true),
        Finish::Done
    );
}

#[test]
fn chunks_go_in_envelope_batches_that_end_with_the_frame() {
    let packets = records_frame(3, 24);
    let mut batch = ChunkScratch::default();
    assert!(!batch.push(true, packets[0].0, &packets[0].1));
    assert!(!batch.push(false, packets[1].0, &packets[1].1));
    assert!(batch.first);
    // The batch is the envelope's own bytes, without the container's leading zero word.
    assert_eq!(batch.bytes, envelope(&packets[..2])[4..]);
    batch.clear();
    assert!(!batch.push(false, packets[2].0, &packets[2].1));
    assert!(
        !batch.first,
        "a batch after the first does not start the frame"
    );
    assert!(
        batch.push(false, packets[3].0, &packets[3].1),
        "the frame's end goes at once"
    );

    // A full batch goes too, and the buffer keeps its allocation for the next one.
    batch.clear();
    let payload = [0u8; 1400];
    let full = (0..)
        .position(|_| batch.push(false, PACKET_CONTIGUOUS, &payload))
        .unwrap();
    assert_eq!(full + 1, CHUNK_BATCH_BYTES.div_ceil(8 + payload.len()));
    let capacity = batch.bytes.capacity();
    batch.clear();
    assert!(batch.bytes.is_empty() && batch.bytes.capacity() == capacity);

    // A frame that starts drops what was left of one that never came.
    batch.push(false, PACKET_CONTIGUOUS, &payload);
    batch.push(true, packets[0].0, &packets[0].1);
    assert_eq!(batch.bytes, envelope(&packets[..1])[4..]);
    assert!(batch.first);
}

#[test]
fn forwarded_batches_give_the_renderer_the_frame_whole_frame_push_gives() {
    for size in [24, 64, 1400] {
        let packets = records_frame(40, size);
        let data = envelope(&packets);
        let mut whole = Vec::new();
        assert!(Records::default().push_frame(&data, |packet| {
            whole.push(packet.to_vec());
            true
        }));
        // What the renderer does with each bridgeDrSubmitChunks call, then the frame.
        let (mut records, mut early, mut batch) = (
            Records::default(),
            EarlyPush::default(),
            ChunkScratch::default(),
        );
        let mut pushed = Vec::new();
        let mut calls = 0;
        for (i, (flags, payload)) in packets.iter().enumerate() {
            if batch.push(i == 0, *flags, payload) {
                calls += 1;
                early.chunks(&mut records, &batch.bytes, batch.first, |packet| {
                    pushed.push(packet.to_vec());
                    true
                });
                batch.clear();
            }
        }
        assert!(batch.bytes.is_empty(), "the end packet sent the rest");
        let before_frame = pushed.len();
        let finish = early.finish(&mut records, &data, |packet| {
            pushed.push(packet.to_vec());
            true
        });
        assert_eq!(finish, Finish::Done, "{size}-byte packets");
        assert_eq!(before_frame, 40, "every record before the frame");
        assert_eq!(
            pushed.last(),
            whole.first(),
            "only the header waits for the frame"
        );
        pushed.sort();
        whole.sort();
        assert_eq!(pushed, whole);
        assert!(calls >= data.len() / CHUNK_BATCH_BYTES);
    }
}

#[test]
fn pcm_packets_become_samples_and_lost_ones_silence() {
    let mut pcm = [7i16; 4];
    assert_eq!(
        pcm_s16le(Some(&[0x01, 0x00, 0xFF, 0xFF, 0x00, 0x80]), &mut pcm),
        3
    );
    assert_eq!(pcm[..3], [1, -1, i16::MIN]);
    assert_eq!(pcm_s16le(None, &mut pcm), 4);
    assert_eq!(pcm, [0; 4]);
    // A packet longer than the buffer is cut to it, never written past it.
    assert_eq!(pcm_s16le(Some(&[1; 12]), &mut pcm), 4);
    assert_eq!(pcm, [0x0101; 4]);
}

#[test]
fn oversized_passthrough_frames_are_dropped_and_logged_once() {
    let mut logged = false;
    let frame = [0u8; MAX_ENCODED_FRAME];
    assert_eq!(playable_frame(Some(&frame), &mut logged), Some(&frame[..]));
    assert_eq!(playable_frame(None, &mut logged), None);
    assert!(!logged);
    let oversized = [0u8; MAX_ENCODED_FRAME + 1];
    assert_eq!(playable_frame(Some(&oversized), &mut logged), None);
    assert!(logged);
    assert_eq!(playable_frame(Some(&oversized), &mut logged), None);
    assert_eq!(playable_frame(Some(&frame), &mut logged), Some(&frame[..]));
}

#[test]
fn jni_submit_errors_and_exceptions_request_idr() {
    assert_eq!(decode_status(Some(DR_OK)), DecodeStatus::Ok);
    assert_eq!(decode_status(Some(-1)), DecodeStatus::NeedIdr);
    assert_eq!(decode_status(None), DecodeStatus::NeedIdr);
}

#[test]
fn launch_curtain_picture_fires_only_once_after_dr_ok() {
    let mut pictured = false;
    assert!(!mark_first_picture(&mut pictured, Some(-1)));
    assert!(!pictured, "DR_NEED_IDR must not mark the first picture");
    assert!(!mark_first_picture(&mut pictured, None));
    assert!(!pictured, "a JNI exception must not mark the first picture");
    assert!(mark_first_picture(&mut pictured, Some(DR_OK)));
    assert!(pictured);
    assert!(!mark_first_picture(&mut pictured, Some(DR_OK)));
}

#[test]
fn audio_stream_stats_tracks_codec_format_and_resets_cleanly() {
    use nightjar_core::rtsp::OpusConfig;
    use nightjar_core::sdp::AudioConfiguration;
    use rubylight_protocol::audio_ext::{CODEC_EAC3, CODEC_OPUS, CODEC_PCM};

    reset_audio_stream_stats();
    assert_eq!(audio_stream_stats(), [0, 0, 0, 0, 0]);

    let opus_setup = AudioSetup {
        configuration: AudioConfiguration::STEREO,
        opus: OpusConfig {
            sample_rate: 48_000,
            channel_count: 2,
            ..OpusConfig::default()
        },
        codec: CODEC_OPUS,
        packet_duration_ms: 5,
        samples_per_frame: 240,
        pcm_format: None,
    };
    record_audio_setup(&opus_setup);
    AUDIO_BYTES.fetch_add(160, Ordering::Relaxed);
    assert_eq!(
        audio_stream_stats(),
        [i64::from(CODEC_OPUS), 2, 48_000, 16, 160]
    );

    let pcm_setup = AudioSetup {
        configuration: AudioConfiguration::SURROUND_51,
        opus: OpusConfig::default(),
        codec: CODEC_PCM,
        packet_duration_ms: 5,
        samples_per_frame: 240,
        pcm_format: None,
    };
    record_audio_setup(&pcm_setup);
    assert_eq!(
        audio_stream_stats(),
        [i64::from(CODEC_PCM), 6, 48_000, 16, 0]
    );

    let eac3_setup = AudioSetup {
        configuration: AudioConfiguration::SURROUND_51,
        opus: OpusConfig::default(),
        codec: CODEC_EAC3,
        packet_duration_ms: 32,
        samples_per_frame: 1536,
        pcm_format: None,
    };
    record_audio_setup(&eac3_setup);
    assert_eq!(
        audio_stream_stats(),
        [i64::from(CODEC_EAC3), 6, 48_000, 0, 0]
    );

    reset_audio_stream_stats();
    assert_eq!(audio_stream_stats(), [0, 0, 0, 0, 0]);

    let hires_pcm = AudioSetup {
        configuration: AudioConfiguration::SURROUND_71,
        opus: OpusConfig {
            sample_rate: 48_000,
            channel_count: 8,
            ..OpusConfig::default()
        },
        codec: CODEC_PCM,
        packet_duration_ms: 2,
        samples_per_frame: 192,
        pcm_format: Some(rubylight_protocol::audio_ext::PcmFormat {
            rate_hz: 96_000,
            bits: 24,
        }),
    };
    assert_eq!(resolved_audio_sample_rate(&hires_pcm), 96_000);
    record_audio_setup(&hires_pcm);
    assert_eq!(
        audio_stream_stats(),
        [i64::from(CODEC_PCM), 8, 96_000, 24, 0]
    );

    let legacy_pcm_default_opus = AudioSetup {
        configuration: AudioConfiguration::STEREO,
        opus: OpusConfig::default(),
        codec: CODEC_PCM,
        packet_duration_ms: 5,
        samples_per_frame: 240,
        pcm_format: None,
    };
    assert_eq!(resolved_audio_sample_rate(&legacy_pcm_default_opus), 48_000);

    reset_audio_stream_stats();
    assert_eq!(audio_stream_stats(), [0, 0, 0, 0, 0]);
}

/// Builds a staged core batch from (first, flags, payload) packets.
fn staged_batch(packets: &[(bool, u32, Vec<u8>)]) -> ChunkBatch {
    let mut batch = ChunkBatch::default();
    for (first, flags, payload) in packets {
        batch.push(*first, *flags, payload);
    }
    batch
}

/// The batches `Video::chunk` + `submit`'s final flush would send for `packets`.
fn chunk_batches(packets: &[(bool, u32, Vec<u8>)]) -> Vec<(Vec<u8>, bool)> {
    let mut batch = ChunkScratch::default();
    let mut out = Vec::new();
    for (first, flags, payload) in packets {
        if batch.push(*first, *flags, payload) {
            out.push((batch.bytes.clone(), batch.first));
            batch.clear();
        }
    }
    if !batch.bytes.is_empty() {
        out.push((batch.bytes.clone(), batch.first));
        batch.clear();
    }
    out
}

/// Runs `dispatch_batch` over consecutive staged batches of `packets` split by `batch_sizes`,
/// then flushes any leftover as `submit()` does.
fn dispatch_in_batches(
    packets: &[(bool, u32, Vec<u8>)],
    batch_sizes: &[usize],
    mut flush: impl FnMut(&[u8], bool),
) -> ChunkScratch {
    let mut scratch = ChunkScratch::default();
    let mut start = 0;
    for &size in batch_sizes {
        let end = (start + size).min(packets.len());
        if start < end {
            dispatch_batch(
                &staged_batch(&packets[start..end]),
                &mut scratch,
                &mut flush,
            );
        }
        start = end;
        if start >= packets.len() {
            break;
        }
    }
    if start < packets.len() {
        dispatch_batch(&staged_batch(&packets[start..]), &mut scratch, &mut flush);
    }
    if !scratch.bytes.is_empty() {
        flush(&scratch.bytes, scratch.first);
        scratch.clear();
    }
    scratch
}

fn records_packets(count: u32, size: usize) -> Vec<(bool, u32, Vec<u8>)> {
    records_frame(count, size)
        .into_iter()
        .enumerate()
        .map(|(i, (flags, payload))| (i == 0, flags, payload))
        .collect()
}

#[test]
fn chunks_are_byte_equivalent_to_chunk_calls_across_batch_splits() {
    for size in [24, 64, 1400] {
        let packets = records_packets(40, size);
        let expected = chunk_batches(&packets);
        for splits in [
            vec![packets.len()],
            vec![1, 1, 3, 5, 17, 100],
            vec![23, 24, 25, 1000],
        ] {
            let mut got = Vec::new();
            dispatch_in_batches(&packets, &splits, |bytes, first| {
                got.push((bytes.to_vec(), first));
            });
            assert_eq!(got, expected, "{size}-byte packets split {splits:?}");
        }
    }
}

#[test]
fn chunk_slice_dispatch_copies_framed_bytes_and_matches_chunk_calls() {
    for size in [24, 1400] {
        let packets = records_packets(40, size);
        let expected = chunk_batches(&packets);
        let batch = staged_batch(&packets);
        let chunks: Vec<VideoChunk<'_>> = batch.chunks().collect();
        let mut scratch = ChunkScratch::default();
        let mut got = Vec::new();
        let taken = dispatch_chunks(&chunks, &mut scratch, |bytes, first| {
            got.push((bytes.to_vec(), first));
        });
        assert_eq!(taken, chunks.len() as i32);
        assert!(scratch.bytes.is_empty());
        assert_eq!(got, expected, "{size}-byte packets");
    }
}

#[test]
fn chunks_hand_the_frame_run_over_in_place_on_frame_end_and_overflow() {
    // One frame ending at its third packet: the whole run is handed to the bridge in place.
    let packets = records_packets(3, 64);
    let batch = staged_batch(&packets);
    let mut scratch = ChunkScratch::default();
    let mut flushes = Vec::new();
    let taken = dispatch_batch(&batch, &mut scratch, |bytes, first| {
        flushes.push((bytes.as_ptr() as usize, bytes.len(), first));
    });
    assert_eq!(taken, batch.len() as i32);
    assert_eq!(flushes.len(), 1);
    assert_eq!(
        flushes[0].0,
        batch.framed_bytes().as_ptr() as usize,
        "zero-copy run"
    );
    assert_eq!(flushes[0].1, batch.framed_bytes().len());
    assert!(flushes[0].2);
    assert!(scratch.bytes.is_empty());

    // Two frames back to back, each ending with PACKET_FRAME_END: two in-place batches.
    let first = records_packets(3, 64);
    let first_len = staged_batch(&first).framed_bytes().len();
    let mut two = first;
    two.extend(records_packets(2, 64));
    let batch2 = staged_batch(&two);
    let mut scratch = ChunkScratch::default();
    let mut origins = Vec::new();
    dispatch_batch(&batch2, &mut scratch, |bytes, first| {
        origins.push((bytes.as_ptr() as usize, bytes.len(), first));
    });
    assert_eq!(origins.len(), 2);
    assert_eq!(origins[0].0, batch2.framed_bytes().as_ptr() as usize);
    assert!(origins[0].2 && origins[1].2);
    assert_eq!(
        origins[1].0,
        batch2.framed_bytes().as_ptr() as usize + first_len
    );

    // More than CHUNK_BATCH_BYTES: each full batch still comes straight from the staged bytes;
    // only the incomplete tail is copied into the scratch buffer for the next call.
    let large: Vec<(bool, u32, Vec<u8>)> = (0..50)
        .map(|i| (i == 0, PACKET_CONTIGUOUS, vec![0x5A; 1400]))
        .collect();
    let large_batch = staged_batch(&large);
    let batch_chunks = CHUNK_BATCH_BYTES.div_ceil(8 + 1400);
    let expected_full = batch_chunks * 1408;
    let base = large_batch.framed_bytes().as_ptr() as usize;
    let end = base + large_batch.framed_bytes().len();
    let mut scratch = ChunkScratch::default();
    let mut direct = Vec::new();
    let mut copied = Vec::new();
    dispatch_batch(&large_batch, &mut scratch, |bytes, first| {
        let start = bytes.as_ptr() as usize;
        if start >= base && start < end {
            direct.push((start, bytes.len(), first));
        } else {
            copied.push(bytes.to_vec());
        }
    });
    assert_eq!(direct.len(), 2);
    assert_eq!(direct[0].0, base);
    assert_eq!(direct[0].1, expected_full);
    assert_eq!(direct[1].0, base + expected_full);
    assert_eq!(direct[1].1, expected_full);
    assert!(copied.is_empty(), "no direct batch is copied");
    assert_eq!(
        scratch.bytes.len(),
        large_batch.framed_bytes().len() - 2 * expected_full
    );
    assert_eq!(
        scratch.bytes,
        large_batch.framed_bytes()[2 * expected_full..],
        "the tail is buffered for the next call"
    );
    // Flattening every flush and the carried tail is the whole staged envelope.
    let mut flattened = Vec::new();
    for d in &direct {
        flattened.extend_from_slice(&large_batch.framed_bytes()[d.0 - base..][..d.1]);
    }
    flattened.extend_from_slice(&scratch.bytes);
    assert_eq!(flattened, large_batch.framed_bytes());
    assert!(!scratch.first);
}

#[test]
fn chunks_drop_an_unfinished_run_at_a_first_boundary() {
    let packets = vec![
        (true, PACKET_CONTIGUOUS, vec![1; 16]),
        (true, PACKET_FRAME_END, vec![2; 24]),
    ];
    let batch = staged_batch(&packets);
    let second = batch.framed_range(1..2).expect("second chunk").to_vec();
    let mut got = Vec::new();
    dispatch_batch(&batch, &mut ChunkScratch::default(), |bytes, first| {
        got.push((bytes.to_vec(), first));
    });
    assert_eq!(got.len(), 1);
    assert!(got[0].1);
    assert_eq!(got[0].0, second);
    assert_eq!(got, chunk_batches(&packets));

    // Carry-over from an earlier batch is dropped too, never flushed or appended.
    let mut got = Vec::new();
    dispatch_in_batches(&packets, &[1, 1], |bytes, first| {
        got.push((bytes.to_vec(), first));
    });
    assert_eq!(got, chunk_batches(&packets));

    // A continuation chunk without `first` keeps the batch's first flag false.
    let continuation = vec![(false, PACKET_FRAME_END, vec![7; 8])];
    let batch = staged_batch(&continuation);
    let mut got = Vec::new();
    dispatch_in_batches(&continuation, &[1], |bytes, first| {
        got.push((bytes.to_vec(), first));
    });
    assert_eq!(got, vec![(batch.framed_bytes().to_vec(), false)]);
    assert_eq!(got, chunk_batches(&continuation));

    // Empty batches touch nothing.
    let mut scratch = ChunkScratch::default();
    let mut flushes = 0;
    assert_eq!(
        dispatch_batch(&ChunkBatch::default(), &mut scratch, |_, _| flushes += 1),
        0
    );
    assert_eq!(flushes, 0);
    assert!(scratch.bytes.is_empty());
}

#[test]
fn direct_audio_outcome_decodes_played_echo_ms_and_fallback_codes() {
    assert_eq!(
        direct_audio_outcome(Some(1)),
        DirectAudioOutcome::Played {
            echo_output_ms: None
        }
    );
    assert_eq!(
        direct_audio_outcome(Some((42 << 2) | 3)),
        DirectAudioOutcome::Played {
            echo_output_ms: Some(42)
        }
    );
    assert_eq!(
        direct_audio_outcome(Some(3)),
        DirectAudioOutcome::Played {
            echo_output_ms: Some(0)
        }
    );
    assert_eq!(
        direct_audio_outcome(Some(0)),
        DirectAudioOutcome::FallbackToArray {
            disable_direct: false
        }
    );
    assert_eq!(
        direct_audio_outcome(Some(-1)),
        DirectAudioOutcome::FallbackToArray {
            disable_direct: true
        }
    );
    assert_eq!(
        direct_audio_outcome(None),
        DirectAudioOutcome::FallbackToArray {
            disable_direct: false
        }
    );
}
