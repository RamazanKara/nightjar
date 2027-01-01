//! Microphone datagrams, client to host, on their own UDP port.
//!
//! Ported from Nightjar's `android_microphone_packet.h`, itself from ClassicOldSong's
//! moonlight-common-c `MicrophoneStream.c` 784fa1d0 (GPL-3.0), the client half of Apollo's
//! microphone passthrough, which Rubylight hosts also take.
//!
//! One datagram per Opus packet: flags 0, type 0x61, sequence (LE u16), client
//! milliseconds (LE u32), magic 0x12345678 (LE), then the Opus packet AES-128-CBC encrypted
//! under the launch's `rikey` with [`crate::crypto::rikey_iv`] and the reference's double
//! padding ([`crate::crypto::CbcPadding::BlockThenPkcs7`]).

pub use rubylight_wire::mic::{
    HEADER as HEADER_BYTES, MAGIC, MAX_PACKET_BYTES, PACKET_TYPE_OPUS, SDP_RTPMAP,
    SDP_RTPMAP_STEREO, build_packet, build_packet_framed_into, build_packet_into,
    build_packet_single, build_packet_single_into,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Key;
    use rubylight_wire::mic;

    const KEY: Key = *b"mic-key-16-bytes";

    #[test]
    fn matches_the_hosts_reference_and_opens_there() {
        for len in [1, 15, 16, 17, 200, 1360] {
            let opus: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let ours = build_packet(&KEY, 0xffff_fff0, 40, 1234, &opus).unwrap();
            assert_eq!(
                ours,
                mic::seal(&KEY, 0xffff_fff0, 40, 1234, &opus),
                "len {len}"
            );
            let packet = mic::parse(&ours).unwrap();
            assert_eq!(mic::open(&KEY, 0xffff_fff0, &packet).unwrap(), opus);
        }
        assert!(build_packet(&KEY, 0, 0, 0, &[]).is_none());
        assert!(build_packet(&KEY, 0, 0, 0, &[0; 1361]).is_none());
    }

    #[test]
    fn single_pkcs7_round_trips_aligned_frames_ending_in_padding_patterns() {
        for pad in 1u8..16 {
            let mut opus = vec![0x5c; 32];
            opus[32 - usize::from(pad)..].fill(pad);
            let ours = build_packet_single(&KEY, 0x1234, u16::from(pad), 555, &opus).unwrap();
            assert_eq!(
                ours,
                mic::seal_single(&KEY, 0x1234, u16::from(pad), 555, &opus),
                "pad {pad}"
            );
            let packet = mic::parse(&ours).unwrap();
            assert_eq!(
                mic::open_single(&KEY, 0x1234, &packet).unwrap(),
                opus,
                "pad {pad}"
            );
        }
        for len in [1, 15, 16, 17, 200, 1375] {
            let opus: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(3)).collect();
            let ours = build_packet_single(&KEY, 0x99, len as u16, 7, &opus).unwrap();
            let packet = mic::parse(&ours).unwrap();
            assert_eq!(mic::open_single(&KEY, 0x99, &packet).unwrap(), opus);
        }
        assert!(build_packet_single(&KEY, 0, 0, 0, &[]).is_none());
        assert!(build_packet_single(&KEY, 0, 0, 0, &[0; 1376]).is_none());
    }
}
