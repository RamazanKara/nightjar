//! PyroWave records envelope assembly and early-chunk emission.
//!
//! Ported from Nightjar's `android_depacketizer.c` (`pyrowave-renderer/frame.h`).

use super::{
    Depacketizer, PYRO_PACKET_CONTIGUOUS, PYRO_PACKET_FRAME_END, PYRO_PACKET_FRAME_START,
    PYRO_PACKET_RECORD_START,
};
use crate::gamestream::video::{
    BufferType, FLAG_EOF, FLAG_SOF, FrameBuffer, FrameType, Io, NV_VIDEO_PACKET_SIZE, Packet,
    VideoSink, le32,
};

impl Depacketizer {
    /// Appends one packet to the records envelope: a zero container count once, then each
    /// packet's length, flags and payload (little endian).
    pub(super) fn append_pyrowave_packet(&mut self, payload: &[u8], flags: u32) -> bool {
        let first = self.buffers.is_empty();
        let Some(added) = (if first { 4usize } else { 0 })
            .checked_add(8)
            .and_then(|hdr| hdr.checked_add(payload.len()))
        else {
            return false;
        };
        if self
            .data
            .len()
            .checked_add(added)
            .is_none_or(|total| total > self.max_frame_bytes)
        {
            return false;
        }
        self.data.reserve(added);
        if first {
            self.data.extend_from_slice(&0u32.to_le_bytes());
        }
        self.data
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.data.extend_from_slice(&flags.to_le_bytes());
        self.data.extend_from_slice(payload);
        let range = 0..self.data.len();
        if first {
            self.buffers.push(FrameBuffer {
                kind: BufferType::PicData,
                range,
            });
        } else {
            self.buffers[0].range = range;
        }
        true
    }

    /// Appends a packet the RTP queue still holds (its block is incomplete): the same as
    /// [`Self::queue_rtp_packet`] without taking the buffer.
    pub(in super::super) fn queue_early_packet<S: VideoSink>(
        &mut self,
        packet: &Packet,
        io: &mut Io<S>,
    ) {
        self.queue_pyrowave_packet(packet, io);
    }

    pub(super) fn queue_pyrowave_packet<S: VideoSink>(&mut self, packet: &Packet, io: &mut Io<S>) {
        let offset = packet.data_offset();
        if packet.len < offset + NV_VIDEO_PACKET_SIZE {
            return;
        }
        let video = &packet.buf[offset..packet.len];
        let payload = &video[NV_VIDEO_PACKET_SIZE..];
        let spi = (le32(video, 0) >> 8) & 0xFF_FFFF;
        let video_flags = video[8];
        let block = (video[11] >> 4) & 3;
        let last_block = (video[11] >> 6) & 3;
        // Vibepollo marks record starts in extraFlags, Rubylight in multiFecFlags.
        let mut flags = if (video[9] | video[10]) & 0x80 != 0 {
            PYRO_PACKET_RECORD_START
        } else {
            0
        };
        if video_flags & FLAG_SOF != 0 && block == 0 {
            flags |= PYRO_PACKET_FRAME_START;
        }
        if video_flags & FLAG_EOF != 0 && block == last_block {
            flags |= PYRO_PACKET_FRAME_END;
        }
        if payload.is_empty() || payload.len() > self.max_packet_bytes {
            return;
        }
        let first = self.buffers.is_empty();
        if !first
            && ((block == self.pyro_last_block
                && spi == self.last_packet_in_stream.wrapping_add(1) & 0xFF_FFFF)
                || (u16::from(block) == u16::from(self.pyro_last_block) + 1
                    && self.pyro_last_block_ended
                    && video_flags & FLAG_SOF != 0))
        {
            flags |= PYRO_PACKET_CONTIGUOUS;
        }
        // When negotiated capture timing is active, the host appends an 8-byte LE capture-start
        // timestamp right after the 8-byte short frame header in the frame-start packet. Strip it
        // here so the records envelope and all PyroWave decoders keep their fixed 8-byte layout.
        let mut capture_start_host_us = 0u64;
        let normalized = if self.capture_timing && flags & PYRO_PACKET_FRAME_START != 0 {
            if payload.len() < 16 || payload[0] != 1 {
                return;
            }
            capture_start_host_us = u64::from_le_bytes([
                payload[8],
                payload[9],
                payload[10],
                payload[11],
                payload[12],
                payload[13],
                payload[14],
                payload[15],
            ]);
            let mut buf = std::mem::take(&mut self.pyro_header_buf);
            buf.clear();
            buf.reserve(payload.len() - 8);
            buf.extend_from_slice(&payload[..8]);
            if flags & PYRO_PACKET_FRAME_END != 0 {
                let last_len = u16::from_le_bytes([buf[4], buf[5]]);
                if last_len < 16 {
                    self.pyro_header_buf = buf;
                    return;
                }
                buf[4..6].copy_from_slice(&(last_len - 8).to_le_bytes());
            }
            buf.extend_from_slice(&payload[16..]);
            Some(buf)
        } else {
            None
        };
        let envelope_payload = normalized.as_deref().unwrap_or(payload);
        let ok = self.append_pyrowave_packet(envelope_payload, flags);
        if ok && self.early {
            io.sink.chunk(first, flags, envelope_payload);
        }
        if let Some(buf) = normalized {
            self.pyro_header_buf = buf;
        }
        if !ok {
            return;
        }
        if first {
            self.next_frame_number = le32(video, 4);
            self.first_packet_receive_time_us = packet.receive_time_us;
            self.first_packet_presentation_time = packet.presentation_time_us;
            self.first_packet_rtp_timestamp = packet.rtp_timestamp;
            self.frame_capture_start_host_us = 0;
            self.frame_host_processing_latency = 0;
        }
        if flags & PYRO_PACKET_FRAME_START != 0 {
            if capture_start_host_us != 0 {
                self.frame_capture_start_host_us = capture_start_host_us;
            }
            if payload.len() >= 3 {
                self.frame_host_processing_latency = u16::from_le_bytes([payload[1], payload[2]]);
            }
        }
        self.last_packet_in_stream = spi;
        self.pyro_last_block = block;
        self.pyro_last_block_ended = video_flags & FLAG_EOF != 0;
    }

    /// Delivers the records envelope collected so far, complete or not.
    pub(in super::super) fn finish_pyrowave_frame<S: VideoSink>(&mut self, io: &mut Io<S>) {
        if self.buffers.is_empty() {
            return;
        }
        self.frame_type = FrameType::Idr;
        self.waiting_for_idr_frame = false;
        self.waiting_for_next_successful_frame = false;
        self.next_frame_number = self.next_frame_number.wrapping_add(1);
        self.reassemble_frame(self.next_frame_number.wrapping_sub(1), false, io);
        self.cleanup_frame_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_pyrowave_packet_rejects_oversized_payload_without_underflow() {
        let cfg = crate::video::VideoConfig {
            format: crate::video::VIDEO_FORMAT_MASK_AV1,
            packet_size: 1392,
            app_version: [7, 1, 431, -1],
            rfi: false,
            pyrowave_records: true,
            colorspace: crate::video::COLORSPACE_REC_709,
            encryption_key: None,
            early_chunks: false,
            capture_timing: false,
        };
        let mut dep = Depacketizer::new(&cfg);
        dep.max_frame_bytes = 16;
        assert!(!dep.append_pyrowave_packet(&[0u8; 20], 0));
        assert!(dep.buffers.is_empty());
        assert!(dep.data.is_empty());
    }
}
