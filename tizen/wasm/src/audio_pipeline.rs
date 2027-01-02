//! GameStream audio receiver + pure-Rust Opus decoding (`rusty-opus`, BSD-3-Clause)
//! into 48 kHz interleaved S16LE PCM packets for Samsung EMSS (`audio/webm; codecs="pcm"`).
//!
//! Supports stereo (2 ch), 5.1 surround (6 ch, both coupled 4-stream and HQ uncoupled
//! 6-stream), and 7.1 surround (8 ch, both coupled 5-stream and HQ uncoupled 8-stream)
//! using the exact RTSP `surround-params` mapping (`OpusStreamLayout`) in SMPTE order
//! (`FL, FR, FC, LFE, RL/BL, RR/BR [, SL, SR]`), plus bounded clock-drift compensation so
//! A/V sync and decoder buffers remain tight over multi-hour sessions.

use nightjar_gamestream::audio::{AudioConfig, AudioEncryption, AudioOutput, AudioReceiver};
use rubylight_wire::aead_media::MediaSuite;
use rusty_opus::OpusDecoder;
use rusty_opus::multistream::{ChannelLayout, OpusMSDecoder};
use serde::{Deserialize, Serialize};

use crate::emss::EMSS_AUDIO_SAMPLE_RATE;
use crate::platform::TizenMediaDecoder;

/// Maximum per-channel sample count for a single 20 ms 48 kHz Opus packet (960 samples).
const MAX_FRAME_SAMPLES_PER_CH: usize = 960;
/// Maximum allowed A/V clock skew before a single packet drop or PTS resync (20 ms).
const MAX_AV_DRIFT_SEC: f64 = 0.020;

/// Explicit Opus multistream layout forwarded from RTSP `DESCRIBE` (`outcome.opus`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct OpusStreamLayout {
    pub channel_count: u8,
    pub streams: u8,
    pub coupled_streams: u8,
    pub mapping: Vec<u8>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AudioPipelineStats {
    pub datagrams_in: u64,
    pub packets_decoded: u64,
    pub plc_frames: u64,
    pub decode_errors: u64,
    pub pcm_bytes_appended: u64,
    pub append_errors: u64,
    pub drift_drops: u64,
    pub drift_resyncs: u64,
}

enum DecoderKind {
    Stereo(OpusDecoder),
    Multistream(OpusMSDecoder),
}

/// Decodes incoming GameStream RTP+FEC audio datagrams via `AudioReceiver` +
/// `rusty-opus` and submits interleaved 48 kHz S16LE PCM packets to `TizenMediaDecoder`.
pub struct AudioPipeline {
    receiver: AudioReceiver,
    decoder: DecoderKind,
    channels: usize,
    frame_samples: usize,
    pts_samples: u64,
    pts_offset_sec: f64,
    last_pts_sec: f64,
    started_us: Option<u64>,
    f32_scratch: Vec<f32>,
    pcm_scratch: Vec<u8>,
    stats: AudioPipelineStats,
}

/// Default SMPTE-ordered Opus multistream layouts when no explicit RTSP `surround-params`
/// were provided (Vorbis mapping family 1 streams remapped to SMPTE channel order):
/// - 5.1: SMPTE `[FL, FR, FC, LFE, RL, RR]` from Vorbis streams `[0, 1, 4, 5, 2, 3]`
/// - 7.1: SMPTE `[FL, FR, FC, LFE, BL, BR, SL, SR]` from Vorbis streams `[0, 1, 6, 7, 4, 5, 2, 3]`
fn default_smpte_layout(ch: usize) -> Result<ChannelLayout, String> {
    match ch {
        6 => ChannelLayout::new(6, 4, 2, vec![0, 1, 4, 5, 2, 3])
            .map_err(|e| format!("ChannelLayout::new(5.1 SMPTE) failed: {e:?}")),
        8 => ChannelLayout::new(8, 5, 3, vec![0, 1, 6, 7, 4, 5, 2, 3])
            .map_err(|e| format!("ChannelLayout::new(7.1 SMPTE) failed: {e:?}")),
        other => Err(format!("unsupported surround channel count: {other}")),
    }
}

impl AudioPipeline {
    /// Creates an Opus audio pipeline for 2 (stereo), 6 (5.1), or 8 (7.1) channels at 48 kHz
    /// using default SMPTE surround mapping when no explicit RTSP layout is provided.
    pub fn new(
        channels: u32,
        packet_duration_ms: u32,
        encryption: Option<AudioEncryption>,
    ) -> Result<Self, String> {
        Self::new_with_layout(channels, packet_duration_ms, None, encryption, None)
    }

    /// Creates an Opus audio pipeline using the exact RTSP `OpusStreamLayout` (supporting
    /// both coupled surround and >=15 Mbps uncoupled HQ surround) and optional AEAD decryption.
    pub fn new_with_layout(
        channels: u32,
        packet_duration_ms: u32,
        layout: Option<&OpusStreamLayout>,
        encryption: Option<AudioEncryption>,
        aead: Option<(MediaSuite, [u8; 16], u32)>,
    ) -> Result<Self, String> {
        let ch = match channels {
            1 | 2 | 6 | 8 => channels as usize,
            other => return Err(format!("unsupported audio channel count: {other}")),
        };
        let duration_ms = packet_duration_ms.clamp(5, 20);
        let frame_samples = ((EMSS_AUDIO_SAMPLE_RATE as usize) * (duration_ms as usize)) / 1000;

        let decoder = if let Some(explicit) = layout
            && explicit.channel_count as usize == ch
            && explicit.streams >= 1
            && explicit.mapping.len() >= ch
        {
            if ch <= 2 && explicit.streams == 1 && explicit.coupled_streams <= 1 {
                let dec = OpusDecoder::new(EMSS_AUDIO_SAMPLE_RATE as i32, ch)
                    .map_err(|e| format!("OpusDecoder::new({ch}ch) failed: {e:?}"))?;
                DecoderKind::Stereo(dec)
            } else {
                let cl = ChannelLayout::new(
                    ch,
                    usize::from(explicit.streams),
                    usize::from(explicit.coupled_streams),
                    explicit.mapping[..ch].to_vec(),
                )
                .map_err(|e| {
                    format!(
                        "ChannelLayout::new({ch}ch, {}s, {}c) failed: {e:?}",
                        explicit.streams, explicit.coupled_streams
                    )
                })?;
                let dec = OpusMSDecoder::with_layout(EMSS_AUDIO_SAMPLE_RATE as i32, cl)
                    .map_err(|e| format!("OpusMSDecoder::with_layout({ch}ch) failed: {e:?}"))?;
                DecoderKind::Multistream(dec)
            }
        } else if ch <= 2 {
            let dec = OpusDecoder::new(EMSS_AUDIO_SAMPLE_RATE as i32, ch)
                .map_err(|e| format!("OpusDecoder::new({ch}ch) failed: {e:?}"))?;
            DecoderKind::Stereo(dec)
        } else {
            let cl = default_smpte_layout(ch)?;
            let dec = OpusMSDecoder::with_layout(EMSS_AUDIO_SAMPLE_RATE as i32, cl)
                .map_err(|e| format!("OpusMSDecoder::with_layout({ch}ch) failed: {e:?}"))?;
            DecoderKind::Multistream(dec)
        };

        let mut receiver = AudioReceiver::new(AudioConfig {
            packet_duration_ms: duration_ms,
            encryption,
        });
        if let Some((suite, key, key_id)) = aead {
            receiver.enable_aead(suite, key, key_id);
        }

        let max_samples = MAX_FRAME_SAMPLES_PER_CH * ch;
        Ok(Self {
            receiver,
            decoder,
            channels: ch,
            frame_samples,
            pts_samples: 0,
            pts_offset_sec: 0.0,
            last_pts_sec: 0.0,
            started_us: None,
            f32_scratch: vec![0.0f32; max_samples],
            pcm_scratch: Vec::with_capacity(max_samples * 2),
            stats: AudioPipelineStats::default(),
        })
    }

    /// Anchors audio PTS drift control to the shared session start clock (`started_us`).
    pub fn set_stream_epoch(&mut self, started_us: u64) {
        self.started_us = Some(started_us);
    }

    pub fn stats(&self) -> &AudioPipelineStats {
        &self.stats
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn last_pts_sec(&self) -> f64 {
        self.last_pts_sec
    }

    /// Signals that the non-blocking audio UDP socket returned `WouldBlock`, ending
    /// `AudioReceiver`'s initial backlog drop window immediately once live audio arrives.
    pub fn on_socket_drained(&mut self) {
        self.receiver.receive_timeout();
    }

    /// Feeds one raw GameStream audio UDP datagram into `AudioReceiver` and decodes
    /// any ready Opus packets (or PLC concealments) into the EMSS audio track, keeping
    /// audio PTS bounded within `MAX_AV_DRIFT_SEC` of the shared stream clock.
    pub fn push_datagram<D: TizenMediaDecoder>(
        &mut self,
        datagram: &[u8],
        now_us: u64,
        sink: &mut D,
        paused: bool,
    ) {
        self.stats.datagrams_in += 1;
        let channels = self.channels;
        let frame_samples = self.frame_samples;
        let decoder = &mut self.decoder;
        let f32_scratch = &mut self.f32_scratch;
        let pcm_scratch = &mut self.pcm_scratch;
        let pts_samples = &mut self.pts_samples;
        let pts_offset_sec = &mut self.pts_offset_sec;
        let last_pts_sec = &mut self.last_pts_sec;
        let started_us = self.started_us;
        let stats = &mut self.stats;

        self.receiver.receive(datagram, now_us, &mut |out| {
            let (opus_bytes, is_lost) = match out {
                AudioOutput::Packet(bytes) => (bytes, false),
                AudioOutput::Lost => (&[][..], true),
            };
            if is_lost {
                stats.plc_frames += 1;
            }

            let decoded = decode_opus_frame(
                decoder,
                opus_bytes,
                if is_lost {
                    frame_samples
                } else {
                    MAX_FRAME_SAMPLES_PER_CH
                },
                channels,
                f32_scratch,
            );
            match decoded {
                Ok(samples_per_ch) => {
                    stats.packets_decoded += 1;
                    let duration_sec = (samples_per_ch as f64) / (EMSS_AUDIO_SAMPLE_RATE as f64);

                    // Compute sample-paced PTS and bound drift against the shared stream clock
                    // so host-vs-TV oscillator skew (e.g. 0.02% over an hour) never grows the
                    // audio queue or drifts away from video PTS.
                    if let Some(epoch_us) = started_us {
                        let clock_sec = (now_us.saturating_sub(epoch_us) as f64) / 1_000_000.0;
                        if *pts_samples == 0 && *pts_offset_sec == 0.0 {
                            *pts_offset_sec = clock_sec;
                        }
                        let nominal_pts =
                            (*pts_samples as f64) / (EMSS_AUDIO_SAMPLE_RATE as f64) + *pts_offset_sec;
                        let drift = nominal_pts - clock_sec;
                        if drift > MAX_AV_DRIFT_SEC {
                            // Host audio clock is running ahead of TV clock: drop this packet
                            // instead of queueing unboundedly in EMSS.
                            stats.drift_drops += 1;
                            *last_pts_sec = clock_sec.max(*last_pts_sec);
                            return;
                        } else if drift < -MAX_AV_DRIFT_SEC {
                            // Host audio clock is running behind TV clock (or after pause/loss):
                            // pull PTS forward to match the shared stream clock.
                            *pts_offset_sec += clock_sec - nominal_pts;
                            stats.drift_resyncs += 1;
                        }
                    }

                    let mut pts_sec =
                        (*pts_samples as f64) / (EMSS_AUDIO_SAMPLE_RATE as f64) + *pts_offset_sec;
                    if *pts_samples > 0 && pts_sec <= *last_pts_sec {
                        pts_sec = *last_pts_sec + 1e-6;
                    }
                    *pts_samples = pts_samples.saturating_add(samples_per_ch as u64);
                    *last_pts_sec = pts_sec;

                    if !paused {
                        let total_samples = samples_per_ch * channels;
                        f32_to_s16le(&f32_scratch[..total_samples], pcm_scratch);
                        if sink
                            .append_audio_packet(pts_sec, duration_sec, pcm_scratch)
                            .is_ok()
                        {
                            stats.pcm_bytes_appended += pcm_scratch.len() as u64;
                        } else {
                            stats.append_errors += 1;
                        }
                    }
                }
                Err(_) => {
                    stats.decode_errors += 1;
                }
            }
        });
    }

    /// Decodes a standalone raw Opus packet directly to S16LE PCM (used by benchmarks
    /// and unit tests that measure pure decode cost per frame).
    pub fn decode_raw_opus(&mut self, opus_bytes: &[u8]) -> Result<&[u8], String> {
        let target = if opus_bytes.is_empty() {
            self.frame_samples
        } else {
            MAX_FRAME_SAMPLES_PER_CH
        };
        let samples_per_ch = decode_opus_frame(
            &mut self.decoder,
            opus_bytes,
            target,
            self.channels,
            &mut self.f32_scratch,
        )?;
        let total_samples = samples_per_ch * self.channels;
        f32_to_s16le(&self.f32_scratch[..total_samples], &mut self.pcm_scratch);
        self.stats.packets_decoded += 1;
        Ok(&self.pcm_scratch)
    }
}

fn decode_opus_frame(
    decoder: &mut DecoderKind,
    packet: &[u8],
    frame_samples: usize,
    channels: usize,
    f32_out: &mut [f32],
) -> Result<usize, String> {
    let needed = frame_samples * channels;
    if f32_out.len() < needed {
        return Err("audio scratch buffer too small".to_owned());
    }
    let slice = &mut f32_out[..needed];
    match decoder {
        DecoderKind::Stereo(dec) => dec
            .decode(packet, frame_samples, slice)
            .map_err(|e| format!("opus stereo decode failed: {e:?}")),
        DecoderKind::Multistream(dec) => dec
            .decode(packet, frame_samples, slice)
            .map_err(|e| format!("opus multistream decode failed: {e:?}")),
    }
}

#[inline]
fn f32_to_s16le(samples: &[f32], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(samples.len() * 2);
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emss::{EmssAudioConfig, EmssError, EmssLatencyMode, EmssPacket, EmssVideoConfig};
    use crate::platform::TrackHandle;
    use rusty_opus::multistream::OpusMSEncoder;
    use rusty_opus::{Application, OpusEncoder};

    #[derive(Default)]
    struct MockAudioSink {
        packets: Vec<(f64, f64, Vec<u8>)>,
    }

    impl TizenMediaDecoder for MockAudioSink {
        fn open_video(
            &mut self,
            _config: &EmssVideoConfig,
            _audio: Option<&EmssAudioConfig>,
            _latency: EmssLatencyMode,
        ) -> Result<TrackHandle, EmssError> {
            Ok(TrackHandle(1))
        }
        fn append_video_packet(
            &mut self,
            _handle: TrackHandle,
            _packet: &EmssPacket<'_>,
        ) -> Result<(), EmssError> {
            Ok(())
        }
        fn append_audio_packet(
            &mut self,
            pts_sec: f64,
            duration_sec: f64,
            pcm_s16le: &[u8],
        ) -> Result<(), EmssError> {
            self.packets.push((pts_sec, duration_sec, pcm_s16le.to_vec()));
            Ok(())
        }
        fn session_id(&self, _handle: TrackHandle) -> i32 {
            1
        }
        fn close(&mut self) -> Result<(), EmssError> {
            Ok(())
        }
    }

    fn build_rtp_audio(seq: u16, timestamp: u32, payload: &[u8]) -> Vec<u8> {
        let mut pkt = Vec::with_capacity(12 + payload.len());
        pkt.push(0x80);
        pkt.push(97); // RTP_PAYLOAD_TYPE_AUDIO
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&timestamp.to_be_bytes());
        pkt.extend_from_slice(&0x11223344u32.to_be_bytes());
        pkt.extend_from_slice(payload);
        pkt
    }

    fn channel_rms_s16le(pcm: &[u8], channels: usize) -> Vec<f64> {
        let frames = pcm.len() / (channels * 2);
        let mut sums = vec![0.0f64; channels];
        for f in 0..frames {
            for c in 0..channels {
                let off = (f * channels + c) * 2;
                let s = f64::from(i16::from_le_bytes([pcm[off], pcm[off + 1]])) / 32767.0;
                sums[c] += s * s;
            }
        }
        sums.into_iter().map(|s| (s / frames.max(1) as f64).sqrt()).collect()
    }

    #[test]
    fn decodes_stereo_opus_rtp_and_conceals_lost_packet() {
        let mut enc = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        enc.bitrate_bps = 96_000;
        let frame = 240usize; // 5 ms at 48 kHz
        let mut tone = vec![0.0f32; frame * 2];
        for i in 0..frame {
            let v = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.4;
            tone[i * 2] = v;
            tone[i * 2 + 1] = v;
        }
        let mut opus_buf = [0u8; 1024];
        let mut pipe = AudioPipeline::new(2, 5, None).unwrap();
        let mut sink = MockAudioSink::default();

        // Feed 20 packets spaced by 5 ms, dropping sequence #8 to trigger PLC.
        for seq in 0u16..20 {
            let len = enc.encode(&tone, frame, &mut opus_buf).unwrap();
            if seq == 8 {
                continue;
            }
            let rtp = build_rtp_audio(seq, u32::from(seq) * 240, &opus_buf[..len]);
            let now_us = 1_000_000 + u64::from(seq) * 5_000;
            pipe.push_datagram(&rtp, now_us, &mut sink, false);
            if seq == 0 {
                pipe.on_socket_drained();
            }
        }

        assert!(pipe.stats().packets_decoded >= 12, "stats={:?}", pipe.stats());
        assert!(pipe.stats().plc_frames >= 1, "expected PLC on dropped seq 8: {:?}", pipe.stats());
        assert_eq!(pipe.stats().decode_errors, 0);
        assert!(sink.packets.iter().all(|(_, _, pcm)| pcm.len() == 960));
        let non_zero = sink.packets.iter().any(|(_, _, pcm)| pcm.iter().any(|&b| b != 0));
        assert!(non_zero, "decoded PCM must contain non-zero sine waveform");
    }

    #[test]
    fn decodes_51_coupled_surround_in_smpte_channel_order() {
        // OpusMSEncoder mapping family 1 takes Vorbis order [FL, FC, FR, RL, RR, LFE].
        // Put energy ONLY in Vorbis index 2 (FR) and verify it lands at SMPTE index 1 (FR),
        // NOT index 2 (FC)!
        let mut enc = OpusMSEncoder::new(48_000, 6, 1, Application::Audio).unwrap();
        enc.set_bitrate(256_000);
        let frame = 240usize;
        let mut pipe = AudioPipeline::new(6, 5, None).unwrap();
        let mut last_pcm = Vec::new();
        for p in 0..8 {
            let mut pcm_in = vec![0.0f32; frame * 6];
            for i in 0..frame {
                let t = (p * frame + i) as f32 / 48_000.0;
                // Vorbis ch 2 = Front-Right -> must appear at SMPTE ch 1 (FR)!
                pcm_in[i * 6 + 2] = (2.0 * std::f32::consts::PI * 500.0 * t).sin() * 0.6;
            }
            let packet = enc.encode(&pcm_in, frame).unwrap();
            last_pcm = pipe.decode_raw_opus(&packet).unwrap().to_vec();
        }
        assert_eq!(last_pcm.len(), 2880);
        let rms = channel_rms_s16le(&last_pcm, 6);
        assert!(
            rms[1] > 0.25 && rms[2] < 0.05,
            "FR must land in SMPTE ch 1 (not FC ch 2): rms={rms:?}"
        );
    }

    /// Encodes `ch` independent mono Opus streams into a genuine RFC 6716 Appendix B
    /// self-delimiting multistream packet (matching Rubylight/Sunshine >=15 Mbps HQ surround).
    fn encode_hq_uncoupled_multistream(
        encoders: &mut [OpusEncoder],
        interleaved: &[f32],
        frame: usize,
    ) -> Vec<u8> {
        let ch = encoders.len();
        let mut mono = vec![0.0f32; frame];
        let mut out = Vec::new();
        let mut buf = [0u8; 512];
        for (c, enc) in encoders.iter_mut().enumerate() {
            for i in 0..frame {
                mono[i] = interleaved[i * ch + c];
            }
            let n = enc.encode(&mono, frame, &mut buf).unwrap();
            assert!(n >= 1);
            if c + 1 < ch {
                // Self-delimited single-frame Opus packet (RFC 6716 §3.2.1 + Appendix B):
                // TOC byte, then 1- or 2-byte length of frame payload, then payload bytes.
                let payload_len = n - 1;
                out.push(buf[0]);
                if payload_len < 252 {
                    out.push(payload_len as u8);
                } else {
                    let b0 = 252 + (payload_len & 3);
                    let b1 = (payload_len - b0) / 4;
                    out.push(b0 as u8);
                    out.push(b1 as u8);
                }
                out.extend_from_slice(&buf[1..n]);
            } else {
                // Last stream uses standard non-self-delimited framing.
                out.extend_from_slice(&buf[..n]);
            }
        }
        out
    }

    #[test]
    fn decodes_51_and_71_hq_uncoupled_surround_using_rtsp_layout() {
        // >=15 Mbps Rubylight/Sunshine HQ surround: 6 uncoupled streams for 5.1,
        // 8 uncoupled streams for 7.1 (SMPTE order).
        for (ch, target_ch) in [(6usize, 3usize /* LFE */), (8usize, 6usize /* SL */)] {
            let mapping: Vec<u8> = (0..ch as u8).collect();
            let mut encoders: Vec<OpusEncoder> = (0..ch)
                .map(|_| {
                    let mut e = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
                    e.bitrate_bps = 64_000;
                    e
                })
                .collect();
            let rtsp_layout = OpusStreamLayout {
                channel_count: ch as u8,
                streams: ch as u8,
                coupled_streams: 0,
                mapping,
            };
            let mut pipe =
                AudioPipeline::new_with_layout(ch as u32, 5, Some(&rtsp_layout), None, None)
                    .unwrap();
            let frame = 240usize;
            let mut last_pcm = Vec::new();
            for p in 0..8 {
                let mut pcm_in = vec![0.0f32; frame * ch];
                for i in 0..frame {
                    let t = (p * frame + i) as f32 / 48_000.0;
                    pcm_in[i * ch + target_ch] =
                        (2.0 * std::f32::consts::PI * 300.0 * t).sin() * 0.6;
                }
                let packet = encode_hq_uncoupled_multistream(&mut encoders, &pcm_in, frame);
                last_pcm = pipe.decode_raw_opus(&packet).unwrap().to_vec();
            }
            assert_eq!(last_pcm.len(), frame * ch * 2);
            let rms = channel_rms_s16le(&last_pcm, ch);
            assert!(
                rms[target_ch] > 0.25,
                "{ch}ch HQ surround target channel {target_ch} missing: rms={rms:?}"
            );
            for (idx, &val) in rms.iter().enumerate() {
                if idx != target_ch {
                    assert!(val < 0.05, "{ch}ch HQ bleed on ch {idx}: rms={rms:?}");
                }
            }
        }
    }
}
