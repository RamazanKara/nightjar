//! Unit tests for Vibepollo / Rubylight 16-byte capture-timing video frame headers on H.264,
//! AV1 (opaque framing with `last_packet_payload_length` trimming), and PyroWave record streams.

use super::*;
use crate::sdp::{VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_PYROWAVE};
use rubylight_protocol::pyrowave::{PACKET_FRAME_END, PACKET_FRAME_START};

#[test]
fn capture_timing_extracts_host_timestamp_from_h264_and_av1_16_byte_headers() {
    // H.264 IDR with 16-byte capture-timing header.
    let mut host = Host::new();
    let mut cfg = config(0x1);
    cfg.capture_timing = true;
    let mut rx = VideoReceiver::new(cfg);

    let capture_us = 123_456_789u64;
    let idr = h264_idr();
    let mut extended_payload = Vec::new();
    extended_payload.extend_from_slice(&capture_us.to_le_bytes());
    extended_payload.extend_from_slice(&idr);

    let mut events = Vec::new();
    for pkt in host.frame(&extended_payload, 2) {
        rx.receive(&pkt, 500, &mut events);
    }
    let decoded = frames(&events);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].capture_start_host_us, capture_us);
    assert_eq!(&decoded[0].data.as_slice()[..idr.len()], idr.as_slice());
    assert!(
        decoded[0].data.as_slice()[idr.len()..]
            .iter()
            .all(|&b| b == 0)
    );

    // AV1 single-packet and multi-packet frames trim trailing padding using last_packet_payload_length.
    for size in [64usize, 2500] {
        let mut av1_host = Host::new();
        let mut av1_cfg = config(VIDEO_FORMAT_AV1_MAIN8);
        av1_cfg.capture_timing = true;
        let mut av1_rx = VideoReceiver::new(av1_cfg);
        let obu: Vec<u8> = (0..size).map(|i| ((i * 7 + 3) % 251) as u8 | 1).collect();
        let mut body = Vec::new();
        body.extend_from_slice(&capture_us.to_le_bytes());
        body.extend_from_slice(&obu);

        let mut av1_events = Vec::new();
        for pkt in av1_host.frame(&body, 2) {
            av1_rx.receive(&pkt, 700, &mut av1_events);
        }
        let av1_frames = frames(&av1_events);
        assert_eq!(av1_frames.len(), 1, "AV1 frame of {size} bytes");
        assert_eq!(av1_frames[0].capture_start_host_us, capture_us);
        assert_eq!(av1_frames[0].data.as_slice(), obu.as_slice());
    }
}

#[test]
fn capture_timing_strips_8_bytes_from_pyrowave_records_envelope() {
    let mut host = Host::new();
    let mut cfg = config(VIDEO_FORMAT_PYROWAVE);
    cfg.pyrowave_records = true;
    cfg.capture_timing = true;
    let mut rx = VideoReceiver::new(cfg);

    // Single-packet PyroWave records frame: Host::frame prepends 8-byte NV short frame header
    // and pads payload to slice = host.packet_size - 16 (1008 B).
    let capture_us = 999_001u64;
    let pyro_payload = [0xABu8; 16];
    let mut body = Vec::new();
    body.extend_from_slice(&capture_us.to_le_bytes());
    body.extend_from_slice(&pyro_payload);

    let mut events = Vec::new();
    for pkt in host.frame(&body, 2) {
        rx.receive(&pkt, 1_000, &mut events);
    }
    let decoded = frames(&events);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].capture_start_host_us, capture_us);

    // Records envelope: [4B zero][4B pkt_len][4B flags][8B NV short frame header][pyro_payload].
    let raw = decoded[0].data.as_slice();
    assert_eq!(u32::from_le_bytes(raw[0..4].try_into().unwrap()), 0);
    let pkt_len = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    let flags = u32::from_le_bytes(raw[8..12].try_into().unwrap());
    assert_eq!(
        flags & (PACKET_FRAME_START | PACKET_FRAME_END),
        PACKET_FRAME_START | PACKET_FRAME_END
    );
    let slice = host.packet_size - 16;
    assert_eq!(pkt_len, slice - 8);
    // Short frame header's last_length (bytes 4..6 LE) was adjusted down by 8 bytes so Records stays valid.
    let short_hdr = &raw[12..20];
    let last_len = u16::from_le_bytes([short_hdr[4], short_hdr[5]]) as usize;
    assert_eq!(last_len, 8 + pyro_payload.len());
    assert_eq!(&raw[20..20 + pyro_payload.len()], &pyro_payload);
}

#[test]
fn wifi_keepawake_datagrams_are_ignored_without_disturbing_video() {
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_protocol::wifi_keepawake::DATAGRAM;

    // Unencrypted and encrypted receivers both ignore 4-byte b"RLKA" keep-awake datagrams
    // before packet counting, decryption, or frame reassembly.
    let key = [0x42u8; 16];
    let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(&key));
    for encrypted in [false, true] {
        let mut host = Host::new();
        let mut cfg = config(0x1);
        if encrypted {
            cfg.encryption_key = Some(key);
        }
        let mut rx = VideoReceiver::new(cfg);
        let mut events = Vec::new();

        // Keep-awake datagrams before any video frame do not count or emit events.
        for t in 0..5 {
            rx.receive(&DATAGRAM, t * 2, &mut events);
        }
        assert!(events.is_empty(), "encrypted={encrypted}");
        assert_eq!(rx.stats().packets_received, 0, "encrypted={encrypted}");

        // Interleaved keep-awake datagrams around a real video frame leave decoding intact.
        let idr = h264_idr();
        let mut packets = host.frame(&idr, 2);
        if encrypted {
            for (n, pkt) in packets.iter_mut().enumerate() {
                let mut iv = [0u8; 12];
                iv[..8].copy_from_slice(&(n as u64).to_le_bytes());
                let tag = cipher
                    .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], pkt)
                    .unwrap();
                let mut datagram = iv.to_vec();
                datagram.extend_from_slice(&1u32.to_le_bytes());
                datagram.extend_from_slice(&tag);
                datagram.extend_from_slice(pkt);
                *pkt = datagram;
            }
        }
        let expected_packets = packets.len() as u64;
        for (i, pkt) in packets.iter().enumerate() {
            rx.receive(&DATAGRAM, 100 + i as u64 * 2, &mut events);
            rx.receive(pkt, 101 + i as u64 * 2, &mut events);
        }
        rx.receive(&DATAGRAM, 200, &mut events);
        assert_eq!(frames(&events).len(), 1, "encrypted={encrypted}");
        assert_eq!(
            rx.stats().packets_received,
            expected_packets,
            "encrypted={encrypted}"
        );
    }
}

#[test]
fn capture_timing_preserves_pyrowave_timestamp_when_packet_1_arrives_before_packet_0() {
    let mut host = Host::new();
    host.fec_percent = 0;
    let mut cfg = config(VIDEO_FORMAT_PYROWAVE);
    cfg.pyrowave_records = true;
    cfg.capture_timing = true;
    let mut rx = VideoReceiver::new(cfg);

    // 2-packet PyroWave records frame (> 1008 B slice).
    let capture_us = 777_888u64;
    let mut body = Vec::new();
    body.extend_from_slice(&capture_us.to_le_bytes());
    body.extend(std::iter::repeat_n(0xCDu8, 1200));

    let mut packets = host.frame(&body, 2);
    assert_eq!(packets.len(), 2);
    // Reorder: deliver packet 1 before packet 0 (PYRO_PACKET_FRAME_START).
    packets.swap(0, 1);

    let mut events = Vec::new();
    for pkt in &packets {
        rx.receive(pkt, 2_000, &mut events);
    }
    let decoded = frames(&events);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].capture_start_host_us, capture_us);
}
