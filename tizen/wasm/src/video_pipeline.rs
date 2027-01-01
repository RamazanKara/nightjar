//! Video receive pipeline connecting Nightjar's `nightjar_gamestream::video::VideoReceiver`
//! (RTP reordering, Reed-Solomon FEC recovery, H.264/HEVC/AV1 depacketization)
//! to a [`TizenMediaDecoder`] (`ElementaryMediaStreamSource`).

use nightjar_gamestream::sdp::{COLORSPACE_REC_709, COLORSPACE_REC_2020, VIDEO_FORMAT_H265_MAIN10, VIDEO_FORMAT_AV1_MAIN10};
use nightjar_gamestream::video::{Frame, FrameType, VideoConfig, VideoReceiver, VideoSignal, VideoSink};
use serde::Serialize;

use crate::emss::{EmssError, EmssLatencyMode, EmssPacket, EmssVideoConfig, build_video_config};
use crate::platform::{TizenMediaDecoder, TrackHandle};

/// Snapshot of video pipeline counters exported to JS / diagnostics.
#[derive(Clone, Debug, Default, Serialize)]
pub struct VideoPipelineStats {
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub datagrams_in: u64,
    pub frames_submitted: u64,
    pub keyframes_submitted: u64,
    pub bytes_submitted: u64,
    pub idr_requests: u64,
    pub append_errors: u64,
    pub last_frame_number: u32,
    pub fec_recovered_packets: u64,
}

/// Active video stream bridging `VideoReceiver` and a `TizenMediaDecoder`.
pub struct VideoStream<D: TizenMediaDecoder> {
    receiver: VideoReceiver,
    decoder: D,
    track: TrackHandle,
    config: EmssVideoConfig,
    frame_duration_sec: f64,
    next_pts_sec: f64,
    stats: VideoPipelineStats,
}

impl<D: TizenMediaDecoder> VideoStream<D> {
    pub fn open(
        mut decoder: D,
        video_format: u32,
        width: u32,
        height: u32,
        fps: u32,
        packet_size: usize,
        latency: EmssLatencyMode,
    ) -> Result<Self, EmssError> {
        let emss_cfg = build_video_config(video_format, width, height, fps)?;
        let track = decoder.open_video(&emss_cfg, None, latency)?;

        let is_10bit = (video_format & (VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_AV1_MAIN10)) != 0;
        let rx_cfg = VideoConfig {
            format: video_format,
            packet_size,
            app_version: [7, 1, 431, -1],
            rfi: false,
            pyrowave_records: false,
            colorspace: if is_10bit {
                COLORSPACE_REC_2020 as u8
            } else {
                COLORSPACE_REC_709 as u8
            },
            encryption_key: None,
            early_chunks: false,
            capture_timing: false,
        };
        let receiver = VideoReceiver::new(rx_cfg);

        let stats = VideoPipelineStats {
            mime_type: emss_cfg.mime_type.to_owned(),
            width,
            height,
            fps,
            ..Default::default()
        };

        Ok(Self {
            receiver,
            decoder,
            track,
            config: emss_cfg,
            frame_duration_sec: 1.0 / f64::from(fps),
            next_pts_sec: 0.0,
            stats,
        })
    }

    pub fn push_datagram(&mut self, datagram: &[u8], now_us: u64) {
        self.stats.datagrams_in += 1;
        let mut sink = EmssSink {
            decoder: &mut self.decoder,
            track: self.track,
            config: &self.config,
            frame_duration_sec: self.frame_duration_sec,
            next_pts_sec: &mut self.next_pts_sec,
            stats: &mut self.stats,
            decoded_frames: Vec::new(),
        };
        self.receiver.receive(datagram, now_us, &mut sink);
        let decoded = sink.decoded_frames;
        for kind in decoded {
            self.receiver.frame_decoded(kind);
        }
        self.stats.fec_recovered_packets = self.receiver.stats().packets_recovered;
    }

    pub fn expire_reorder(&mut self, now_us: u64) {
        let mut sink = EmssSink {
            decoder: &mut self.decoder,
            track: self.track,
            config: &self.config,
            frame_duration_sec: self.frame_duration_sec,
            next_pts_sec: &mut self.next_pts_sec,
            stats: &mut self.stats,
            decoded_frames: Vec::new(),
        };
        self.receiver.expire_reorder(now_us, &mut sink);
        let decoded = sink.decoded_frames;
        for kind in decoded {
            self.receiver.frame_decoded(kind);
        }
        self.stats.fec_recovered_packets = self.receiver.stats().packets_recovered;
    }

    pub fn stats(&self) -> &VideoPipelineStats {
        &self.stats
    }

    pub fn close(mut self) -> Result<VideoPipelineStats, EmssError> {
        self.decoder.close()?;
        Ok(self.stats)
    }
}

struct EmssSink<'a, D: TizenMediaDecoder> {
    decoder: &'a mut D,
    track: TrackHandle,
    config: &'a EmssVideoConfig,
    frame_duration_sec: f64,
    next_pts_sec: &'a mut f64,
    stats: &'a mut VideoPipelineStats,
    decoded_frames: Vec<FrameType>,
}

impl<D: TizenMediaDecoder> VideoSink for EmssSink<'_, D> {
    fn frame(&mut self, frame: Frame) -> Result<(), Frame> {
        let payload = frame.data();
        let is_keyframe = frame.frame_type == FrameType::Idr;
        let session_id = self.decoder.session_id(self.track);
        let pts = *self.next_pts_sec;
        let packet = EmssPacket {
            pts_sec: pts,
            dts_sec: pts,
            duration_sec: self.frame_duration_sec,
            is_keyframe,
            width: self.config.width,
            height: self.config.height,
            framerate_num: self.config.framerate_num,
            framerate_den: self.config.framerate_den,
            session_id,
            data: payload,
        };
        match self.decoder.append_video_packet(self.track, &packet) {
            Ok(()) => {
                *self.next_pts_sec += self.frame_duration_sec;
                self.stats.frames_submitted += 1;
                if is_keyframe {
                    self.stats.keyframes_submitted += 1;
                }
                self.stats.bytes_submitted += payload.len() as u64;
                self.stats.last_frame_number = frame.number;
                self.decoded_frames.push(frame.frame_type);
                Ok(())
            }
            Err(_) => {
                self.stats.append_errors += 1;
                self.stats.idr_requests += 1;
                Ok(())
            }
        }
    }

    fn signal(&mut self, signal: VideoSignal) {
        if matches!(signal, VideoSignal::RequestIdr | VideoSignal::RetryIdr) {
            self.stats.idr_requests += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_gamestream::fec::ReedSolomon;
    use nightjar_gamestream::sdp::{VIDEO_FORMAT_H264, VIDEO_FORMAT_H265_MAIN10};

    #[derive(Default)]
    struct RecordingDecoder {
        opened_mime: Option<String>,
        opened_latency: Option<EmssLatencyMode>,
        packets: Vec<(f64, bool, Vec<u8>)>,
        closed: bool,
    }

    impl TizenMediaDecoder for RecordingDecoder {
        fn open_video(
            &mut self,
            config: &EmssVideoConfig,
            _audio: Option<&crate::emss::EmssAudioConfig>,
            latency: EmssLatencyMode,
        ) -> Result<TrackHandle, EmssError> {
            self.opened_mime = Some(config.mime_type.to_owned());
            self.opened_latency = Some(latency);
            Ok(TrackHandle(7))
        }

        fn append_video_packet(
            &mut self,
            handle: TrackHandle,
            packet: &EmssPacket<'_>,
        ) -> Result<(), EmssError> {
            assert_eq!(handle, TrackHandle(7));
            self.packets
                .push((packet.pts_sec, packet.is_keyframe, packet.data.to_vec()));
            Ok(())
        }

        fn session_id(&self, _handle: TrackHandle) -> i32 {
            1
        }

        fn close(&mut self) -> Result<(), EmssError> {
            self.closed = true;
            Ok(())
        }
    }

    /// Minimal GameStream single-block RTP+FEC packetizer matching `gamestream/src/video/tests.rs`.
    struct TestPacketizer {
        seq: u16,
        spi: u32,
        frame: u32,
        fec_percent: usize,
        packet_size: usize,
    }

    impl TestPacketizer {
        fn new(packet_size: usize) -> Self {
            Self {
                seq: 100,
                spi: 0,
                frame: 1,
                fec_percent: 20,
                packet_size,
            }
        }

        fn frame(&mut self, payload: &[u8], kind: u8) -> Vec<Vec<u8>> {
            let slice = self.packet_size - 16;
            let mut data = vec![1, 0, 0, kind];
            let total = payload.len() + 8;
            let last = if total.is_multiple_of(slice) {
                slice
            } else {
                total % slice
            };
            data.extend_from_slice(&(last as u16).to_le_bytes());
            data.extend_from_slice(&[0, 0]);
            data.extend_from_slice(payload);
            let count = total.div_ceil(slice);
            let parity = (count * self.fec_percent).div_ceil(100);
            let mut shards: Vec<Vec<u8>> = (0..count + parity)
                .map(|i| {
                    let mut s = vec![0u8; self.packet_size + 16];
                    if i < count {
                        s[16..20].copy_from_slice(&((self.spi + i as u32) << 8).to_le_bytes());
                        s[24] = 1
                            | if i == 0 { 4 } else { 0 }
                            | if i == count - 1 { 2 } else { 0 };
                        s[26] = 0x10;
                        let chunk = &data[(i * slice).min(data.len())..((i + 1) * slice).min(data.len())];
                        s[32..32 + chunk.len()].copy_from_slice(chunk);
                    }
                    s
                })
                .collect();
            if parity > 0 {
                let rs = ReedSolomon::new(count, parity).unwrap();
                let mut refs: Vec<&mut [u8]> = shards.iter_mut().map(|s| &mut s[..]).collect();
                rs.encode(&mut refs, self.packet_size + 16).unwrap();
            }
            for (i, s) in shards.iter_mut().enumerate() {
                s[0] = 0x90;
                s[2..4].copy_from_slice(&self.seq.wrapping_add(i as u16).to_be_bytes());
                s[4..8].copy_from_slice(&self.frame.wrapping_mul(1500).to_be_bytes());
                s[20..24].copy_from_slice(&self.frame.to_le_bytes());
                let info = ((i as u32) << 12)
                    | ((count as u32) << 22)
                    | ((self.fec_percent as u32) << 4);
                s[28..32].copy_from_slice(&info.to_le_bytes());
            }
            self.seq = self.seq.wrapping_add((count + parity) as u16);
            self.spi += count as u32;
            self.frame = self.frame.wrapping_add(1);
            shards
        }
    }

    #[test]
    fn reorders_and_fec_recovers_h264_and_hevc_frames_into_decoder() {
        let mut host = TestPacketizer::new(1024);
        // Synthetic H.264 Annex-B IDR (SPS + PPS + IDR slice spanning multiple RTP shards)
        let mut idr = Vec::new();
        idr.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9]);
        idr.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0]);
        idr.extend_from_slice(&[0, 0, 0, 1, 0x65]);
        idr.extend((0..2400).map(|i| ((i * 31 + 7) & 0xff) as u8));

        let mut p1 = vec![0, 0, 0, 1, 0x41];
        p1.extend((0..1200).map(|i| ((i * 17 + 3) & 0xff) as u8));

        let mut p2 = vec![0, 0, 0, 1, 0x41];
        p2.extend((0..1200).map(|i| ((i * 13 + 9) & 0xff) as u8));

        let idr_shards = host.frame(&idr, 2);
        let p1_shards = host.frame(&p1, 1);
        let p2_shards = host.frame(&p2, 1);

        let dec = RecordingDecoder::default();
        let mut stream = VideoStream::open(
            dec,
            VIDEO_FORMAT_H264,
            1920,
            1080,
            60,
            1024,
            EmssLatencyMode::UltraLow,
        )
        .unwrap();

        // Deliver IDR with shard 1 dropped (recovered by parity shard) and shards reordered!
        assert!(idr_shards.len() >= 4);
        stream.push_datagram(&idr_shards[2], 1_000);
        stream.push_datagram(&idr_shards[0], 1_100);
        stream.push_datagram(&idr_shards[3], 1_200); // parity recovers missing shard 1
        for (idx, shard) in p1_shards.iter().enumerate() {
            stream.push_datagram(shard, 17_000 + (idx as u64) * 50);
        }
        for (idx, shard) in p2_shards.iter().enumerate() {
            stream.push_datagram(shard, 33_000 + (idx as u64) * 50);
        }

        let stats = stream.stats().clone();
        assert_eq!(stats.mime_type, r#"video/mp4; codecs="avc1.64002A""#);
        assert_eq!(stats.frames_submitted, 3);
        assert_eq!(stats.keyframes_submitted, 1);
        assert_eq!(stats.fec_recovered_packets, 1);
        assert_eq!(stream.decoder.packets.len(), 3);
        assert!(stream.decoder.packets[0].1);
        assert!(!stream.decoder.packets[1].1);
        assert!(!stream.decoder.packets[2].1);
        // H.264 keeps trailing zero padding from the final RTP shard.
        assert_eq!(&stream.decoder.packets[0].2[..idr.len()], &idr[..]);
        assert!(stream.decoder.packets[0].2[idr.len()..].iter().all(|&b| b == 0));
        assert_eq!(&stream.decoder.packets[1].2[..p1.len()], &p1[..]);
        assert!(stream.decoder.packets[1].2[p1.len()..].iter().all(|&b| b == 0));
        assert_eq!(&stream.decoder.packets[2].2[..p2.len()], &p2[..]);
        assert!(stream.decoder.packets[2].2[p2.len()..].iter().all(|&b| b == 0));
        assert!(stream.decoder.packets[1].0 > stream.decoder.packets[0].0);
        assert!(stream.decoder.packets[2].0 > stream.decoder.packets[1].0);

        let _ = stream.close().unwrap();

        // Also check 4K60 HEVC Main10 HDR10 track config
        let dec_hevc = RecordingDecoder::default();
        let hevc_stream = VideoStream::open(
            dec_hevc,
            VIDEO_FORMAT_H265_MAIN10,
            3840,
            2160,
            60,
            1024,
            EmssLatencyMode::UltraLow,
        )
        .unwrap();
        assert_eq!(
            hevc_stream.stats().mime_type,
            r#"video/mp4; codecs="hev1.2.4.L153.B0""#
        );
    }

    #[test]
    fn write_recorded_video_fixtures_if_requested() {
        let Ok(out_path) = std::env::var("NIGHTJAR_TIZEN_WRITE_VIDEO_FIXTURES") else {
            return;
        };
        let mut h264_host = TestPacketizer::new(1024);
        let mut h264_idr = Vec::new();
        h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9]);
        h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0]);
        h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x65]);
        h264_idr.extend((0..2400).map(|i| ((i * 31 + 7) & 0xff) as u8));
        let mut h264_p1 = vec![0, 0, 0, 1, 0x41];
        h264_p1.extend((0..1200).map(|i| ((i * 17 + 3) & 0xff) as u8));
        let mut h264_p2 = vec![0, 0, 0, 1, 0x41];
        h264_p2.extend((0..1200).map(|i| ((i * 13 + 9) & 0xff) as u8));

        let h264_idr_shards = h264_host.frame(&h264_idr, 2);
        let h264_p1_shards = h264_host.frame(&h264_p1, 1);
        let h264_p2_shards = h264_host.frame(&h264_p2, 1);

        // Deliver IDR reordered with shard 1 dropped (recovered by parity shard 3!)
        let mut h264_datagrams = Vec::new();
        h264_datagrams.push((1_000u64, hex(&h264_idr_shards[2])));
        h264_datagrams.push((1_100u64, hex(&h264_idr_shards[0])));
        h264_datagrams.push((1_200u64, hex(&h264_idr_shards[3])));
        for (i, s) in h264_p1_shards.iter().enumerate() {
            h264_datagrams.push((17_000 + (i as u64) * 50, hex(s)));
        }
        for (i, s) in h264_p2_shards.iter().enumerate() {
            h264_datagrams.push((33_000 + (i as u64) * 50, hex(s)));
        }

        let mut hevc_host = TestPacketizer::new(1024);
        // Synthetic HEVC Main10 HDR10 IDR (VPS + SPS + PPS + IDR_W_RADL) + P-frame
        let mut hevc_idr = Vec::new();
        hevc_idr.extend_from_slice(&[0, 0, 0, 1, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff]);
        hevc_idr.extend_from_slice(&[0, 0, 0, 1, 0x42, 0x01, 0x01, 0x02, 0x20, 0x00]);
        hevc_idr.extend_from_slice(&[0, 0, 0, 1, 0x44, 0x01, 0xc1, 0x73, 0xd1, 0x89]);
        hevc_idr.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01]);
        hevc_idr.extend((0..2200).map(|i| ((i * 29 + 11) & 0xff) as u8));
        let mut hevc_p1 = vec![0, 0, 0, 1, 0x02, 0x01];
        hevc_p1.extend((0..1100).map(|i| ((i * 19 + 5) & 0xff) as u8));

        let hevc_idr_shards = hevc_host.frame(&hevc_idr, 2);
        let hevc_p1_shards = hevc_host.frame(&hevc_p1, 1);
        let mut hevc_datagrams = Vec::new();
        // Drop shard 0 of HEVC IDR and deliver out of order to test FEC recovery on HEVC too!
        hevc_datagrams.push((2_000u64, hex(&hevc_idr_shards[2])));
        hevc_datagrams.push((2_100u64, hex(&hevc_idr_shards[1])));
        hevc_datagrams.push((2_200u64, hex(&hevc_idr_shards[3])));
        for (i, s) in hevc_p1_shards.iter().enumerate() {
            hevc_datagrams.push((18_667 + (i as u64) * 50, hex(s)));
        }

        let json = serde_json::json!({
            "h264_1080p60": {
                "videoFormat": VIDEO_FORMAT_H264,
                "width": 1920,
                "height": 1080,
                "fps": 60,
                "packetSize": 1024,
                "expectedMime": r#"video/mp4; codecs="avc1.64002A""#,
                "expectedFecRecovered": 1,
                "expectedFrames": [
                    { "keyframe": true, "payloadHex": hex(&h264_idr) },
                    { "keyframe": false, "payloadHex": hex(&h264_p1) },
                    { "keyframe": false, "payloadHex": hex(&h264_p2) },
                ],
                "datagrams": h264_datagrams,
            },
            "hevc_4k60_hdr10": {
                "videoFormat": VIDEO_FORMAT_H265_MAIN10,
                "width": 3840,
                "height": 2160,
                "fps": 60,
                "packetSize": 1024,
                "expectedMime": r#"video/mp4; codecs="hev1.2.4.L153.B0""#,
                "expectedFecRecovered": 1,
                "expectedFrames": [
                    { "keyframe": true, "payloadHex": hex(&hevc_idr) },
                    { "keyframe": false, "payloadHex": hex(&hevc_p1) },
                ],
                "datagrams": hevc_datagrams,
            }
        });
        std::fs::write(out_path, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    }

    fn hex(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }
}
