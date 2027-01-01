//! Ordered sound output and input statistics for the renderer.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from reception on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

/// One step of audio for the decoder, in order.
#[derive(Debug, PartialEq, Eq)]
pub enum AudioOutput<'a> {
    /// A packet's payload: Opus, PCM, or one chunk of an AC3 or E-AC3 frame.
    Packet(&'a [u8]),
    /// A packet was lost: run packet loss concealment for one packet duration.
    Lost,
}

/// Audio delivery, recovery and decryption counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioStats {
    pub packet_count_audio: u32,
    pub packet_count_fec: u32,
    pub packet_count_fec_recovered: u32,
    pub packet_count_fec_failed: u32,
    pub packet_count_oos: u32,
    pub packet_count_invalid: u32,
    pub packet_count_fec_invalid: u32,
    pub decrypt_failures: u32,
}
