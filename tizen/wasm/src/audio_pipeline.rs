//! GameStream audio receiver + pure-Rust Opus decoding (`rusty-opus`, BSD-3-Clause)
//! into 48 kHz interleaved S16LE PCM packets for Samsung EMSS (`audio/webm; codecs="pcm"`).

use nightjar_gamestream::audio::{AudioConfig, AudioEncryption, AudioOutput, AudioReceiver};
use rusty_opus::OpusDecoder;
use rusty_opus::multistream::{ChannelLayout, OpusMSDecoder};
use serde::Serialize;

use crate::emss::EMSS_AUDIO_SAMPLE_RATE;
use crate::platform::TizenMediaDecoder;

/// Maximum per-channel sample count for a single 20 ms 48 kHz Opus packet (960 samples).
const MAX_FRAME_SAMPLES_PER_CH: usize = 960;

#[derive(Clone, Debug, Default, Serialize)]
pub struct AudioPipelineStats {
    pub datagrams_in: u64,
    pub packets_decoded: u64,
    pub plc_frames: u64,
    pub decode_errors: u64,
    pub pcm_bytes_appended: u64,
    pub append_errors: u64,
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
    f32_scratch: Vec<f32>,
    pcm_scratch: Vec<u8>,
    stats: AudioPipelineStats,
}

impl AudioPipeline {
    /// Creates an Opus audio pipeline for 2 (stereo), 6 (5.1), or 8 (7.1) channels at 48 kHz.
    pub fn new(
        channels: u32,
        packet_duration_ms: u32,
        encryption: Option<AudioEncryption>,
    ) -> Result<Self, String> {
        let ch = match channels {
            1 | 2 | 6 | 8 => channels as usize,
            other => return Err(format!("unsupported audio channel count: {other}")),
        };
        let duration_ms = packet_duration_ms.clamp(5, 20);
        let frame_samples = ((EMSS_AUDIO_SAMPLE_RATE as usize) * (duration_ms as usize)) / 1000;
        let decoder = if ch <= 2 {
            let dec = OpusDecoder::new(EMSS_AUDIO_SAMPLE_RATE as i32, ch)
                .map_err(|e| format!("OpusDecoder::new({ch}ch) failed: {e:?}"))?;
            DecoderKind::Stereo(dec)
        } else {
            let layout = ChannelLayout::surround(ch, 1)
                .map_err(|e| format!("ChannelLayout::surround({ch}ch) failed: {e:?}"))?;
            let dec = OpusMSDecoder::with_layout(EMSS_AUDIO_SAMPLE_RATE as i32, layout)
                .map_err(|e| format!("OpusMSDecoder::with_layout({ch}ch) failed: {e:?}"))?;
            DecoderKind::Multistream(dec)
        };

        let receiver = AudioReceiver::new(AudioConfig {
            packet_duration_ms: duration_ms,
            encryption,
        });

        let max_samples = MAX_FRAME_SAMPLES_PER_CH * ch;
        Ok(Self {
            receiver,
            decoder,
            channels: ch,
            frame_samples,
            pts_samples: 0,
            f32_scratch: vec![0.0f32; max_samples],
            pcm_scratch: Vec::with_capacity(max_samples * 2),
            stats: AudioPipelineStats::default(),
        })
    }

    pub fn stats(&self) -> &AudioPipelineStats {
        &self.stats
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Signals that the non-blocking audio UDP socket returned `WouldBlock`, ending
    /// `AudioReceiver`'s initial backlog drop window immediately once live audio arrives.
    pub fn on_socket_drained(&mut self) {
        self.receiver.receive_timeout();
    }

    /// Feeds one raw GameStream audio UDP datagram into `AudioReceiver` and decodes
    /// any ready Opus packets (or PLC concealments) into the EMSS audio track.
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
                    let total_samples = samples_per_ch * channels;
                    f32_to_s16le(&f32_scratch[..total_samples], pcm_scratch);
                    let pts_sec = (*pts_samples as f64) / (EMSS_AUDIO_SAMPLE_RATE as f64);
                    let duration_sec = (samples_per_ch as f64) / (EMSS_AUDIO_SAMPLE_RATE as f64);
                    *pts_samples = pts_samples.saturating_add(samples_per_ch as u64);
                    if !paused {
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
        // Each 5 ms stereo S16LE packet = 240 samples * 2 ch * 2 bytes = 960 bytes.
        assert!(sink.packets.iter().all(|(_, _, pcm)| pcm.len() == 960));
        let non_zero = sink.packets.iter().any(|(_, _, pcm)| pcm.iter().any(|&b| b != 0));
        assert!(non_zero, "decoded PCM must contain non-zero sine waveform");
    }

    #[test]
    fn decodes_51_surround_multistream_opus() {
        let mut enc = OpusMSEncoder::new(48_000, 6, 1, Application::Audio).unwrap();
        let frame = 240usize;
        let pcm_in = vec![0.15f32; frame * 6];
        let packet = enc.encode(&pcm_in, frame).unwrap();

        let mut pipe = AudioPipeline::new(6, 5, None).unwrap();
        let pcm_out = pipe.decode_raw_opus(&packet).unwrap();
        // 240 samples * 6 channels * 2 bytes = 2880 bytes.
        assert_eq!(pcm_out.len(), 2880);
    }
}
