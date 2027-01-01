//! Prefix SEI reaches the decoder: HDR10+ and HDR Vivid ride in it on HEVC. The AUD
//! still goes, and frame starts, key frames and the parameter sets come out as before.

use super::*;

const HEVC: u32 = 0x100;

fn nal(out: &mut Vec<u8>, header: &[u8], body_len: usize) -> std::ops::Range<usize> {
    let start = out.len();
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(header);
    out.extend((0..body_len as u32).map(|i| (i % 247) as u8 | 1));
    start..out.len()
}

/// An HEVC prefix SEI with a T.35 payload, as the host splices HDR10+ in.
fn hevc_sei(out: &mut Vec<u8>) -> std::ops::Range<usize> {
    nal(out, &[0x4e, 0x01, 0x04, 0x40, 0xb5], 60)
}

fn hevc_aud(out: &mut Vec<u8>) {
    nal(out, &[0x46, 0x01, 0x50], 0);
}

/// Receives each payload as one frame (kind 2 IDR, 1 P).
fn receive(format: u32, payloads: &[(&[u8], u8)]) -> Vec<VideoEvent> {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(format));
    let mut events = Vec::new();
    for (payload, kind) in payloads {
        for packet in host.frame(payload, *kind) {
            rx.receive(&packet, 1_000_000, &mut events);
        }
    }
    events
}

fn kinds(frame: &Frame) -> Vec<BufferType> {
    frame.buffers().iter().map(|b| b.kind).collect()
}

/// The picture data as renderers submit it: every PicData buffer back to back.
fn picture(frame: &Frame) -> Vec<u8> {
    frame
        .buffer_slices()
        .filter(|(kind, _)| *kind == BufferType::PicData)
        .flat_map(|(_, bytes)| bytes.iter().copied())
        .collect()
}

#[test]
fn large_prefix_sei_can_push_the_key_slice_into_another_packet() {
    for (format, sei_header, slice_header) in [
        (HEVC, &[0x4e, 0x01][..], &[0x26, 0x01][..]),
        (0x1, &[0x06][..], &[0x65][..]),
    ] {
        let mut sets = Vec::new();
        if format == HEVC {
            nal(&mut sets, &[0x40, 0x01], 20);
            nal(&mut sets, &[0x42, 0x01], 30);
            nal(&mut sets, &[0x44, 0x01], 6);
        } else {
            nal(&mut sets, &[0x67], 20);
            nal(&mut sets, &[0x68], 6);
        }
        // Include start codes straddling a packet boundary as well as a multi-packet SEI.
        let boundary = PACKET_SIZE - 16 - 8;
        for slice_start in [boundary - 2, boundary, 2500] {
            let mut idr = sets.clone();
            let body = slice_start - sets.len() - 4 - sei_header.len();
            nal(&mut idr, sei_header, body);
            nal(&mut idr, slice_header, 100);
            let events = receive(format, &[(&idr, 2)]);
            let decoded = frames(&events);
            assert_eq!(decoded.len(), 1, "format {format}, slice at {slice_start}");
            assert_eq!(decoded[0].frame_type, FrameType::Idr);
            assert_eq!(
                &picture(decoded[0])[..idr.len() - sets.len()],
                &idr[sets.len()..]
            );
        }
    }
}

#[test]
fn large_prefix_sei_does_not_make_an_inter_slice_a_recovery_frame() {
    let mut payload = Vec::new();
    nal(&mut payload, &[0x40, 0x01], 20);
    nal(&mut payload, &[0x42, 0x01], 30);
    nal(&mut payload, &[0x44, 0x01], 6);
    nal(&mut payload, &[0x4e, 0x01], 2500);
    nal(&mut payload, &[0x02, 0x01], 100);
    let events = receive(HEVC, &[(&payload, 2), (&hevc_idr(), 2)]);
    let decoded = frames(&events);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].number, 2);
}

#[test]
fn hevc_p_frames_keep_their_prefix_sei() {
    let mut p = Vec::new();
    hevc_aud(&mut p);
    let sei = hevc_sei(&mut p);
    let slice = nal(&mut p, &[0x02, 0x01], 3000);
    let events = receive(HEVC, &[(&hevc_idr(), 2), (&p, 1)]);
    let frames = frames(&events);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[1].frame_type, FrameType::P);
    assert!(kinds(frames[1]).iter().all(|&k| k == BufferType::PicData));
    // The AUD goes; the SEI and the slice follow each other unchanged.
    assert_eq!(&frames[1].data()[..slice.end - sei.start], &p[sei.start..]);
}

/// A key frame without SEI, so the receiver takes the P-frames after it.
fn hevc_idr() -> Vec<u8> {
    let mut idr = Vec::new();
    nal(&mut idr, &[0x40, 0x01], 20);
    nal(&mut idr, &[0x42, 0x01], 30);
    nal(&mut idr, &[0x44, 0x01], 6);
    nal(&mut idr, &[0x26, 0x01], 1000);
    idr
}

#[test]
fn hevc_key_frames_carry_the_sei_after_their_parameter_sets() {
    let mut idr = Vec::new();
    hevc_aud(&mut idr);
    let vps = nal(&mut idr, &[0x40, 0x01], 20);
    let sps = nal(&mut idr, &[0x42, 0x01], 30);
    let pps = nal(&mut idr, &[0x44, 0x01], 6);
    let sei = hevc_sei(&mut idr);
    let slice = nal(&mut idr, &[0x26, 0x01], 3000);
    let events = receive(HEVC, &[(&idr, 2)]);
    let frames = frames(&events);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].frame_type, FrameType::Idr);
    let kinds = kinds(frames[0]);
    assert_eq!(
        kinds[..5],
        [
            BufferType::Vps,
            BufferType::Sps,
            BufferType::Pps,
            BufferType::PicData,
            BufferType::PicData
        ]
    );
    let slices: Vec<_> = frames[0].buffer_slices().map(|(_, b)| b).collect();
    assert_eq!(
        slices[..4],
        [&idr[vps], &idr[sps], &idr[pps], &idr[sei.clone()]]
    );
    assert_eq!(
        &picture(frames[0])[..slice.end - sei.start],
        &idr[sei.start..]
    );
}

/// SEI before the parameter sets moves behind them: a renderer writes each parameter set
/// at the start of its buffer, over picture data queued before it.
#[test]
fn sei_before_the_parameter_sets_moves_behind_them() {
    let mut idr = Vec::new();
    hevc_aud(&mut idr);
    let first = hevc_sei(&mut idr);
    nal(&mut idr, &[0x40, 0x01], 20);
    nal(&mut idr, &[0x42, 0x01], 30);
    let between = hevc_sei(&mut idr);
    let pps = nal(&mut idr, &[0x44, 0x01], 6);
    let slice = nal(&mut idr, &[0x26, 0x01], 3000);
    let events = receive(HEVC, &[(&idr, 2)]);
    let frames = frames(&events);
    assert_eq!(frames[0].frame_type, FrameType::Idr);
    let kinds = kinds(frames[0]);
    assert_eq!(
        kinds[..3],
        [BufferType::Vps, BufferType::Sps, BufferType::Pps]
    );
    assert!(kinds[3..].iter().all(|&k| k == BufferType::PicData));
    let mut expected = idr[first].to_vec();
    expected.extend_from_slice(&idr[between]);
    expected.extend_from_slice(&idr[slice]);
    assert_eq!(&picture(frames[0])[..expected.len()], &expected[..]);
    assert_eq!(
        frames[0].buffer_slices().nth(2).unwrap().1,
        &idr[pps],
        "the PPS stays whole"
    );
}

#[test]
fn h264_keeps_sei_and_still_drops_a_p_frames_pps() {
    let mut idr = Vec::new();
    nal(&mut idr, &[0x09, 0xf0], 0);
    let sei = nal(&mut idr, &[0x06, 0x05], 20);
    nal(&mut idr, &[0x67, 0x42, 0x00, 0x1f], 8);
    nal(&mut idr, &[0x68, 0xce], 3);
    let idr_slice = nal(&mut idr, &[0x65], 2000);
    let mut p = Vec::new();
    nal(&mut p, &[0x09, 0xf0], 0);
    let p_sei = nal(&mut p, &[0x06, 0x05], 20);
    nal(&mut p, &[0x68, 0xce], 3);
    let p_slice = nal(&mut p, &[0x41], 2000);
    let events = receive(0x1, &[(&idr, 2), (&p, 1)]);
    let frames = frames(&events);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].frame_type, FrameType::Idr);
    assert_eq!(
        kinds(frames[0])[..3],
        [BufferType::Sps, BufferType::Pps, BufferType::PicData]
    );
    let mut expected = idr[sei].to_vec();
    expected.extend_from_slice(&idr[idr_slice]);
    assert_eq!(&picture(frames[0])[..expected.len()], &expected[..]);
    assert_eq!(frames[1].frame_type, FrameType::P);
    let mut expected = p[p_sei].to_vec();
    expected.extend_from_slice(&p[p_slice]);
    assert_eq!(&frames[1].data()[..expected.len()], &expected[..]);
}

#[test]
fn frames_without_sei_are_unchanged() {
    let mut idr = Vec::new();
    hevc_aud(&mut idr);
    nal(&mut idr, &[0x40, 0x01], 20);
    nal(&mut idr, &[0x42, 0x01], 30);
    nal(&mut idr, &[0x44, 0x01], 6);
    let slice = nal(&mut idr, &[0x26, 0x01], 3000);
    let mut p = Vec::new();
    hevc_aud(&mut p);
    let p_slice = nal(&mut p, &[0x02, 0x01], 3000);
    let events = receive(HEVC, &[(&idr, 2), (&p, 1)]);
    let frames = frames(&events);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].frame_type, FrameType::Idr);
    let (kind, first) = frames[0].buffer_slices().nth(3).unwrap();
    assert_eq!(kind, BufferType::PicData);
    assert!(first.starts_with(&idr[slice.start..slice.start + 6]));
    assert_eq!(frames[1].frame_type, FrameType::P);
    assert_eq!(&frames[1].data()[..p_slice.len()], &p[p_slice]);
}

#[test]
fn hevc_start_distinguishes_a_missing_packet_from_a_whole_frame_without_a_key_slice() {
    let mut host = Host::with_packet_size(1392);
    let mut rx = VideoReceiver::new(VideoConfig {
        packet_size: 1392,
        ..config(HEVC)
    });
    let mut events = Vec::new();
    let mut bytes = hevc_idr();
    bytes.resize(2206, 0x80);
    let first = host.frame(&bytes, 2);
    rx.receive(&first[0], 1_000_000, &mut events);
    assert_eq!(rx.first_skipped(), None);
    let mut rejected = bytes.clone();
    // An IDR marker on the packet cannot make an inter slice an entry point.
    let at = rejected
        .windows(5)
        .position(|w| w == [0, 0, 0, 1, 0x26])
        .unwrap();
    rejected[at + 4] = 0x02;
    for p in host.frame(&rejected, 2) {
        rx.receive(&p, 1_500_000, &mut events);
    }
    // Frame 2 waits in the reorder queue until the missing shard of
    // frame 1 has had its grace period, just as on an idle receive.
    assert_eq!(rx.first_skipped(), None);
    rx.expire_reorder(1_501_000, &mut events);
    let blocks = fec_blocks(&events);
    assert!(blocks.iter().any(|b| b.frame == 1 && b.unrecovered));
    assert!(blocks.iter().any(|b| b.frame == 2 && !b.unrecovered));
    assert!(frames(&events).is_empty());
    assert_eq!(rx.first_skipped(), Some(2));
    for p in host.frame(&bytes, 2) {
        rx.receive(&p, 2_000_000, &mut events);
    }
    let frames = frames(&events);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].number, 3);
    assert_eq!(frames[0].frame_type, FrameType::Idr);
}
