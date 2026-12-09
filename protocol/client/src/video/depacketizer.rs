//! Frame reassembly from the RTP queue's ordered packets: frame headers, Annex B parsing for
//! H.264 and HEVC, the IDR and RFI wait states, and loss reporting. Port of
//! `VideoDepacketizer.c` and Nightjar's `android_depacketizer.c` (PyroWave record envelopes).

mod annexb;
mod pyrowave;

use std::ops::Range;

use super::{
    is_before24, is_before32, le32, BufferType, Codec, Frame, FrameBuffer, FrameType, Io, Packet,
    VideoConfig, VideoSignal, VideoSink, COLORSPACE_REC_2020, FLAG_CONTAINS_PIC_DATA, FLAG_EOF,
    FLAG_SOF, NV_VIDEO_PACKET_SIZE,
};

const CONSECUTIVE_DROP_LIMIT: u32 = 120;

const NV_VIDEO_PACKET_EXTRA_FLAG_LTR_FRAME: u8 = 0x1;

/// Flags of each packet in a PyroWave records envelope (`pyrowave-renderer/frame.h`).
pub const PYRO_PACKET_CONTIGUOUS: u32 = 1;
pub const PYRO_PACKET_RECORD_START: u32 = 2;
pub const PYRO_PACKET_FRAME_START: u32 = 4;
pub const PYRO_PACKET_FRAME_END: u32 = 8;

/// A window into a packet payload (`BUFFER_DESC`).
#[derive(Clone, Copy)]
struct Desc {
    offset: usize,
    length: usize,
}

pub(super) struct Depacketizer {
    codec: Codec,
    sunshine: bool,
    header_size: fn(u8) -> u32,
    capture_timing: bool,
    records: bool,
    /// Give each envelope packet to the sink as it is appended ([`VideoSink::chunk`]).
    early: bool,
    /// The largest PyroWave payload one packet may carry, and the largest frame assembled:
    /// 1400 and 4092 x 1400 for a stock stream, the negotiated size and 4092 times it for jumbo.
    max_packet_bytes: usize,
    max_frame_bytes: usize,
    colorspace: u8,
    pub(super) hdr_active: bool,

    /// The frame being assembled: its bytes and buffer list (`nalChainHead`).
    data: Vec<u8>,
    buffers: Vec<FrameBuffer>,

    next_frame_number: u32,
    start_frame_number: u32,
    waiting_for_next_successful_frame: bool,
    waiting_for_idr_frame: bool,
    waiting_for_ref_inval_frame: bool,
    last_packet_in_stream: u32,
    decoding_frame: bool,
    frame_type: FrameType,
    frame_after_invalidation: bool,
    last_packet_payload_length: u16,
    strict_idr_frame_wait: bool,
    synthetic_pts_base_us: u64,
    frame_host_processing_latency: u16,
    first_packet_receive_time_us: u64,
    first_packet_presentation_time: u64,
    first_packet_rtp_timestamp: u32,
    frame_capture_start_host_us: u64,
    drop_state_pending: bool,
    idr_frame_processed: bool,
    consecutive_frame_drops: u32,
    /// The decode queue overflowed and since then only whole frames were dropped, waiting for
    /// the key frame it requested: those are the decoder's backlog, not network loss. Any other
    /// drop (a lost or abandoned frame) ends it.
    decoder_overflow: bool,

    pyro_last_block: u8,
    pyro_last_block_ended: bool,
    /// Reusable buffer for stripping the 8-byte capture timestamp from a PyroWave frame-start
    /// packet before passing the normalized 8-byte header into the records envelope.
    pyro_header_buf: Vec<u8>,

    /// The SEI ranges a key frame's first packet holds back, kept for its capacity.
    held: Vec<Range<usize>>,

    /// Packets of the frame in progress processed ahead of its last block
    /// ([`Self::queue_ahead`]), and the state from before the first of them.
    ahead: usize,
    rewind_to: Rewind,
}

/// The state a packet that only builds the frame can change ([`Depacketizer::is_quiet`]).
#[derive(Clone, Copy, Default)]
struct Rewind {
    data_len: usize,
    buffers_len: usize,
    waiting_for_next_successful_frame: bool,
    waiting_for_idr_frame: bool,
    waiting_for_ref_inval_frame: bool,
    last_packet_in_stream: u32,
    decoding_frame: bool,
    frame_type: FrameType,
    frame_after_invalidation: bool,
    last_packet_payload_length: u16,
    synthetic_pts_base_us: u64,
    frame_host_processing_latency: u16,
    first_packet_receive_time_us: u64,
    first_packet_presentation_time: u64,
    first_packet_rtp_timestamp: u32,
    frame_capture_start_host_us: u64,
}

/// Frame header length by host version and the header's first byte.
fn header_size_for(config: &VideoConfig) -> fn(u8) -> u32 {
    if config.at_least(7, 1, 450) {
        |first| if first == 0x01 { 8 } else { 44 }
    } else if config.at_least(7, 1, 446) {
        |first| if first == 0x01 { 8 } else { 41 }
    } else {
        |first| if first == 0x01 { 8 } else { 24 }
    }
}

impl Depacketizer {
    pub(super) fn new(config: &VideoConfig) -> Self {
        // Stock streams keep their old 1400-byte allowance even though an encrypted stream
        // negotiates 1360; a jumbo stream gets the size it announced.
        let max_packet_bytes = config
            .packet_size
            .max(1400)
            .min(rubylight_protocol::video_packet::MAX_VIDEO_PACKET as usize);
        Self {
            codec: config.codec(),
            sunshine: config.sunshine(),
            header_size: header_size_for(config),
            capture_timing: config.capture_timing,
            records: config.pyrowave_records,
            early: config.pyrowave_records && config.early_chunks,
            max_packet_bytes,
            max_frame_bytes: 4092 * max_packet_bytes,
            colorspace: config.colorspace,
            hdr_active: false,
            data: Vec::new(),
            buffers: Vec::new(),
            next_frame_number: 1,
            start_frame_number: 0,
            waiting_for_next_successful_frame: false,
            waiting_for_idr_frame: true,
            waiting_for_ref_inval_frame: false,
            last_packet_in_stream: u32::MAX,
            decoding_frame: false,
            frame_type: FrameType::P,
            frame_after_invalidation: false,
            last_packet_payload_length: 0,
            strict_idr_frame_wait: !config.rfi,
            synthetic_pts_base_us: 0,
            frame_host_processing_latency: 0,
            first_packet_receive_time_us: 0,
            first_packet_presentation_time: 0,
            first_packet_rtp_timestamp: 0,
            frame_capture_start_host_us: 0,
            drop_state_pending: false,
            idr_frame_processed: false,
            consecutive_frame_drops: 0,
            decoder_overflow: false,
            pyro_last_block: 0,
            pyro_last_block_ended: false,
            pyro_header_buf: Vec::new(),
            held: Vec::new(),
            ahead: 0,
            rewind_to: Rewind::default(),
        }
    }

    pub(super) fn reserve(&mut self, bytes: usize) {
        self.data.reserve(bytes);
    }

    /// Raises the PyroWave envelope cap when GF(2^16) FEC is active so frames above the legacy
    /// 4092-packet limit are not truncated on reassembly.
    pub(super) fn enable_gf16(&mut self) {
        self.max_frame_bytes = self
            .max_frame_bytes
            .max(rubylight_protocol::pyrowave::MAX_FRAME_BYTES);
    }

    /// The largest frame this stream may assemble: 4092 packets of its negotiated size.
    #[cfg(test)]
    pub(super) fn max_frame_bytes(&self) -> usize {
        self.max_frame_bytes
    }

    /// Strict key-frame recovery from now on (`VideoReceiver::recover_with_idr_only`); a wait
    /// for an invalidation becomes a wait for a key frame.
    pub(super) fn require_idr(&mut self) {
        // Already strict: nothing changes, so the blocks processed ahead stay processed.
        if self.strict_idr_frame_wait && !self.waiting_for_ref_inval_frame {
            return;
        }
        self.rewind();
        self.strict_idr_frame_wait = true;
        if std::mem::take(&mut self.waiting_for_ref_inval_frame) {
            self.waiting_for_idr_frame = true;
        }
    }

    pub(super) fn idr_frame_processed(&mut self) {
        self.idr_frame_processed = true;
    }

    #[cfg(test)]
    pub(super) fn idr_decoded(&self) -> bool {
        self.idr_frame_processed
    }

    fn cleanup_frame_state(&mut self) {
        self.data.clear();
        self.buffers.clear();
    }

    /// Drops the frame in progress and decides whether recovery needs a key frame or RFI.
    fn drop_frame_state<S: VideoSink>(&mut self, io: &mut Io<S>) {
        self.decoder_overflow = false;
        io.stats.frame_drops += 1;
        self.reset_dropped_frame(io);
    }

    /// Drops a frame that arrived whole but has no room in the decode queue: the overflowing
    /// frame and every whole frame dropped until the key frame it requested.
    fn drop_frame_state_for_decoder<S: VideoSink>(&mut self, io: &mut Io<S>) {
        self.decoder_overflow = true;
        io.stats.decoder_drops += 1;
        self.reset_dropped_frame(io);
    }

    fn reset_dropped_frame<S: VideoSink>(&mut self, io: &mut Io<S>) {
        self.drop_state_pending = false;
        if self.strict_idr_frame_wait
            || !self.idr_frame_processed
            || self.waiting_for_idr_frame
            || (!self.buffers.is_empty() && self.frame_type == FrameType::Idr)
        {
            self.waiting_for_idr_frame = true;
        } else {
            self.waiting_for_ref_inval_frame = true;
        }

        self.consecutive_frame_drops += 1;
        if self.consecutive_frame_drops == CONSECUTIVE_DROP_LIMIT {
            self.consecutive_frame_drops = 0;
            self.waiting_for_idr_frame = true;
            io.sink.signal(VideoSignal::RequestIdr);
        }

        self.cleanup_frame_state();
    }

    pub(super) fn request_decoder_refresh<S: VideoSink>(&mut self, sink: &mut S) {
        self.rewind();
        self.waiting_for_idr_frame = true;
        sink.flush_frames();
        // Dropped at the next frame boundary, where it cannot corrupt a frame in progress.
        self.drop_state_pending = true;
        sink.signal(VideoSignal::RequestIdr);
    }

    /// Hands the assembled frame to the sink.
    fn reassemble_frame<S: VideoSink>(
        &mut self,
        frame_number: u32,
        frame_is_ltr: bool,
        io: &mut Io<S>,
    ) {
        if self.buffers.is_empty() {
            return;
        }
        let (mut storage, buffers) = io.pools.frame_storage();
        // The frame's bytes move into the pooled storage and its empty vector comes here, so
        // neither side allocates. Pooled storage is unshared; anything else is copied by `seal`.
        if let Some(bytes) = std::sync::Arc::get_mut(&mut storage) {
            std::mem::swap(bytes, &mut self.data);
        } else {
            storage = std::sync::Arc::new(std::mem::take(&mut self.data));
        }
        let data = super::FrameBytes::seal(storage);
        let buffers = std::mem::replace(&mut self.buffers, buffers);
        let frame_type =
            if buffers[0].kind != BufferType::PicData || self.frame_type == FrameType::Idr {
                FrameType::Idr
            } else {
                FrameType::P
            };
        let frame = Frame {
            number: frame_number,
            frame_type,
            after_invalidation: self.frame_after_invalidation,
            host_processing_latency: self.frame_host_processing_latency,
            receive_time_us: self.first_packet_receive_time_us,
            enqueue_time_us: io.now_us,
            presentation_time_us: self.first_packet_presentation_time,
            rtp_timestamp: self.first_packet_rtp_timestamp,
            capture_start_host_us: self.frame_capture_start_host_us,
            hdr_active: self.hdr_active,
            colorspace: if self.hdr_active {
                COLORSPACE_REC_2020
            } else {
                self.colorspace
            },
            data,
            buffers,
        };
        if let Err(frame) = io.sink.frame(frame) {
            // The decode queue overflowed: recover with a key frame. This frame, the flushed
            // ones and every whole frame dropped until the key frame are decoder drops.
            self.waiting_for_idr_frame = true;
            io.pools.recycle_frame(frame.data, frame.buffers);
            self.drop_frame_state_for_decoder(io);
            io.stats.decoder_drops += io.sink.flush_frames() as u64;
            io.sink.signal(VideoSignal::RequestIdr);
            return;
        }
        io.stats.frames_completed += 1;
        self.decoder_overflow = false;
        io.sink.signal(VideoSignal::FrameReceived {
            frame: frame_number,
            ltr: frame_is_ltr,
        });
        self.consecutive_frame_drops = 0;
        // The next RFI range starts after this frame.
        self.start_frame_number = self.next_frame_number;
    }

    fn detected_frame_loss<S: VideoSink>(&self, io: &mut Io<S>, last: u32) {
        io.sink.signal(VideoSignal::InvalidateFrames {
            first: self.start_frame_number,
            last,
        });
    }

    /// Drops the current frame after it turned out unusable and asks for recovery.
    fn abandon_frame<S: VideoSink>(&mut self, frame_index: u32, io: &mut Io<S>) {
        self.decoding_frame = false;
        self.next_frame_number = frame_index.wrapping_add(1);
        self.drop_frame_state(io);
        if self.waiting_for_idr_frame {
            io.sink.signal(VideoSignal::RequestIdr);
        } else {
            self.detected_frame_loss(io, frame_index);
        }
    }

    fn process_rtp_payload<S: VideoSink>(
        &mut self,
        video: &[u8],
        receive_time_us: u64,
        presentation_time_us: u64,
        rtp_timestamp: u32,
        io: &mut Io<S>,
    ) {
        let stream_packet_index = (le32(video, 0) >> 8) & 0xFF_FFFF;
        let frame_index = le32(video, 4);
        let flags = video[8];
        let extra_flags = video[9];
        let block = (video[11] >> 4) & 0x3;
        let last_block = (video[11] >> 6) & 0x3;
        let data = &video[NV_VIDEO_PACKET_SIZE..];
        let mut cur = Desc {
            offset: 0,
            length: data.len(),
        };

        let marker = flags & !FLAG_CONTAINS_PIC_DATA;
        let first_packet = (marker == (FLAG_SOF | FLAG_EOF) || marker == FLAG_SOF) && block == 0;
        let last_packet = flags & FLAG_EOF != 0 && block == last_block;

        // Packets of a frame already dropped.
        if is_before32(frame_index, self.next_frame_number) {
            return;
        }

        // Catches corrupt FEC recoveries that slipped past the RTP queue.
        let expected_index = self.last_packet_in_stream.wrapping_add(1) & 0xFF_FFFF;
        if is_before24(stream_packet_index, expected_index)
            || (flags & FLAG_SOF == 0 && stream_packet_index != expected_index)
        {
            self.abandon_frame(frame_index, io);
            return;
        }

        if first_packet {
            if is_before32(self.next_frame_number, frame_index) {
                // The network dropped whole frames; wait for the next complete one.
                self.next_frame_number = frame_index;
                self.waiting_for_next_successful_frame = true;
                self.drop_frame_state(io);
            }

            self.decoding_frame = true;
            self.frame_type = FrameType::P;
            self.frame_after_invalidation = false;
            self.first_packet_receive_time_us = receive_time_us;

            // Some Sunshine versions send no PTS; synthesize one from the receive time.
            if self.synthetic_pts_base_us == 0 {
                self.synthetic_pts_base_us = receive_time_us;
            }
            self.first_packet_presentation_time = if presentation_time_us == 0 && frame_index > 0 {
                receive_time_us.wrapping_sub(self.synthetic_pts_base_us)
            } else {
                presentation_time_us
            };
            self.first_packet_rtp_timestamp = rtp_timestamp;
            self.frame_capture_start_host_us = 0;
        }

        self.last_packet_in_stream = stream_packet_index;

        let mut frame_header_size = 0;
        // The first packet's prefix SEI after the AUD, which the decoder gets (HDR10+ among it).
        let mut sei = cur.offset..cur.offset;
        if first_packet && cur.length > 0 {
            if cur.length >= 4 {
                match data[cur.offset + 3] {
                    2 | 4 | 5 => {
                        // Codecs without a parsed bitstream trust the header's IDR marker.
                        if data[cur.offset + 3] == 2 && self.codec == Codec::Opaque {
                            self.waiting_for_idr_frame = false;
                            self.waiting_for_next_successful_frame = false;
                            self.frame_type = FrameType::Idr;
                        }
                        if data[cur.offset + 3] == 5 {
                            self.frame_after_invalidation = true;
                        }
                        if self.waiting_for_ref_inval_frame {
                            self.waiting_for_ref_inval_frame = false;
                            self.waiting_for_next_successful_frame = false;
                        }
                    }
                    _ => {}
                }
            } else if self.waiting_for_ref_inval_frame {
                // Truncated header without frame-type byte: fall back to loss signal.
                self.detected_frame_loss(io, frame_index.wrapping_sub(1));
                self.waiting_for_ref_inval_frame = false;
                self.waiting_for_next_successful_frame = false;
            }

            if self.sunshine && cur.length >= 3 {
                self.frame_host_processing_latency =
                    u16::from_le_bytes([data[cur.offset + 1], data[cur.offset + 2]]);
            }

            // Opaque codecs need the exact length of the last packet's payload.
            if self.codec == Codec::Opaque && cur.length >= 6 {
                self.last_packet_payload_length =
                    u16::from_le_bytes([data[cur.offset + 4], data[cur.offset + 5]]);
            }

            let base_header = (self.header_size)(data[0]);
            if self.capture_timing && data[0] == 0x01 {
                frame_header_size =
                    base_header + rubylight_protocol::capture_latency::CAPTURE_TIMING_BYTES as u32;
                if cur.length >= frame_header_size as usize {
                    let start = cur.offset + base_header as usize;
                    self.frame_capture_start_host_us = u64::from_le_bytes([
                        data[start],
                        data[start + 1],
                        data[start + 2],
                        data[start + 3],
                        data[start + 4],
                        data[start + 5],
                        data[start + 6],
                        data[start + 7],
                    ]);
                }
            } else {
                frame_header_size = base_header;
            }
            if cur.length >= frame_header_size as usize {
                cur.offset += frame_header_size as usize;
                cur.length -= frame_header_size as usize;
            }

            if self.codec != Codec::Opaque {
                if Self::start_sequence(data, cur).is_none() {
                    Self::skip_to_next_nal_or_end(data, &mut cur);
                }
                if self.is_access_unit_delimiter(data, cur) {
                    Self::skip_to_next_nal_or_end(data, &mut cur);
                }
                // Skipped only to find what follows: the SEI stays in the frame.
                sei = cur.offset..cur.offset;
                while self.is_sei_nal(data, cur) {
                    Self::skip_to_next_nal_or_end(data, &mut cur);
                }
                sei.end = cur.offset;
            }
        }

        if self.codec != Codec::Opaque {
            if first_packet && self.is_idr_frame_start(data, cur) {
                self.process_avc_hevc_payload_slow(data, cur, sei);
            } else {
                // Intel's H.264 Media Foundation encoder prepends a PPS to each P-frame.
                if first_packet && self.is_picture_parameter_set_nal(data, cur) {
                    if !sei.is_empty() {
                        self.queue_fragment(&data[sei]);
                    }
                    Self::skip_to_next_nal_or_end(data, &mut cur);
                } else {
                    cur.length += cur.offset - sei.start;
                    cur.offset = sei.start;
                }
                self.queue_fragment(&data[cur.offset..cur.offset + cur.length]);
            }
        } else {
            if last_packet {
                let length = u32::from(self.last_packet_payload_length);
                if length > frame_header_size && length - frame_header_size <= cur.length as u32 {
                    cur.length = (length - frame_header_size) as usize;
                } else {
                    self.abandon_frame(frame_index, io);
                    return;
                }
            }
            self.queue_fragment(&data[cur.offset..cur.offset + cur.length]);
        }

        if last_packet {
            self.decoding_frame = false;
            self.next_frame_number = frame_index.wrapping_add(1);

            if self.waiting_for_idr_frame || self.waiting_for_ref_inval_frame {
                if self.waiting_for_idr_frame {
                    // Request the key frame only once a frame arrived whole, when the network
                    // has likely recovered.
                    if self.waiting_for_next_successful_frame {
                        io.sink.signal(VideoSignal::RequestIdr);
                    }
                } else {
                    self.detected_frame_loss(io, frame_index);
                }
                self.waiting_for_next_successful_frame = false;
                if self.decoder_overflow && self.waiting_for_idr_frame {
                    self.drop_frame_state_for_decoder(io);
                } else {
                    self.drop_frame_state(io);
                }
                return;
            }

            if self.drop_state_pending {
                if !self.buffers.is_empty() && self.frame_type == FrameType::Idr {
                    // Keep a key frame: it is the recovery the drop is waiting for.
                    self.drop_state_pending = false;
                } else {
                    self.drop_frame_state(io);
                    return;
                }
            }

            self.reassemble_frame(
                frame_index,
                extra_flags & NV_VIDEO_PACKET_EXTRA_FLAG_LTR_FRAME != 0,
                io,
            );
        }
    }

    /// The RTP queue found a frame unrecoverable (`notifyFrameLost`).
    pub(super) fn notify_frame_lost<S: VideoSink>(
        &mut self,
        frame_number: u32,
        _speculative: bool,
        io: &mut Io<S>,
    ) {
        self.rewind();
        self.drop_frame_state(io);
        if !self.waiting_for_idr_frame {
            self.next_frame_number = frame_number.wrapping_add(1);
            self.detected_frame_loss(io, frame_number);
        }
    }

    /// Processes a whole frame reassembled from GF(2^16) FEC blocks.
    pub(super) fn process_gf16_frame<S: VideoSink>(
        &mut self,
        gf: &mut crate::fec_gf16::Gf16Frame,
        extra_flags: u8,
        receive_time_us: u64,
        rtp_timestamp: u32,
        io: &mut Io<S>,
    ) {
        let frame_index = gf.frame_index;
        if is_before32(frame_index, self.next_frame_number) {
            return;
        }
        if is_before32(self.next_frame_number, frame_index) {
            self.next_frame_number = frame_index;
            self.waiting_for_next_successful_frame = true;
            self.drop_frame_state(io);
        }
        self.cleanup_frame_state();
        self.decoding_frame = true;
        self.frame_type = FrameType::P;
        self.frame_after_invalidation = false;
        self.frame_capture_start_host_us = gf.capture_start_host_us;
        self.first_packet_receive_time_us = receive_time_us;
        if self.synthetic_pts_base_us == 0 {
            self.synthetic_pts_base_us = receive_time_us;
        }
        let presentation_time_us = u64::from(rtp_timestamp) * 1000 / 90;
        self.first_packet_presentation_time = if presentation_time_us == 0 && frame_index > 0 {
            receive_time_us.wrapping_sub(self.synthetic_pts_base_us)
        } else {
            presentation_time_us
        };
        self.first_packet_rtp_timestamp = rtp_timestamp;
        if self.sunshine {
            self.frame_host_processing_latency = gf.host_latency;
        }
        match gf.frame_type {
            2 | 4 | 5 => {
                if gf.frame_type == 2 && self.codec == Codec::Opaque {
                    self.waiting_for_idr_frame = false;
                    self.waiting_for_next_successful_frame = false;
                    self.frame_type = FrameType::Idr;
                }
                if gf.frame_type == 5 {
                    self.frame_after_invalidation = true;
                }
                if self.waiting_for_ref_inval_frame {
                    self.waiting_for_ref_inval_frame = false;
                    self.waiting_for_next_successful_frame = false;
                }
            }
            _ => {}
        }
        if self.records {
            let data = gf.data.as_slice();
            let chunk_cap = self.max_packet_bytes.max(16);
            let total_len = 8 + data.len();
            let last_rem = total_len % chunk_cap;
            let last_len = if last_rem == 0 { chunk_cap } else { last_rem };
            let latency_bytes = gf.host_latency.to_le_bytes();
            let last_len_bytes = (last_len as u16).to_le_bytes();
            let nv_header = [
                1,
                latency_bytes[0],
                latency_bytes[1],
                2,
                last_len_bytes[0],
                last_len_bytes[1],
                0,
                0,
            ];
            let first_take = data.len().min(chunk_cap - 8);
            let mut first_chunk = std::mem::take(&mut self.pyro_header_buf);
            first_chunk.clear();
            first_chunk.reserve(8 + first_take);
            first_chunk.extend_from_slice(&nv_header);
            first_chunk.extend_from_slice(&data[..first_take]);
            let mut first_flags = PYRO_PACKET_FRAME_START | PYRO_PACKET_RECORD_START;
            if first_take == data.len() {
                first_flags |= PYRO_PACKET_FRAME_END;
            }
            let ok = self.append_pyrowave_packet(&first_chunk, first_flags);
            if ok && self.early {
                io.sink.chunk(true, first_flags, &first_chunk);
            }
            self.pyro_header_buf = first_chunk;
            if !ok {
                self.cleanup_frame_state();
                return;
            }
            let mut offset = first_take;
            while offset < data.len() {
                let end = (offset + chunk_cap).min(data.len());
                let mut flags = PYRO_PACKET_CONTIGUOUS;
                if end == data.len() {
                    flags |= PYRO_PACKET_FRAME_END;
                }
                if !self.append_pyrowave_packet(&data[offset..end], flags) {
                    self.cleanup_frame_state();
                    return;
                }
                if self.early {
                    io.sink.chunk(false, flags, &data[offset..end]);
                }
                offset = end;
            }
            self.frame_type = FrameType::Idr;
            self.waiting_for_idr_frame = false;
            self.waiting_for_next_successful_frame = false;
            self.decoding_frame = false;
            self.next_frame_number = frame_index.wrapping_add(1);
            self.reassemble_frame(frame_index, false, io);
            self.cleanup_frame_state();
            return;
        }
        if self.codec != Codec::Opaque {
            let mut cur = Desc {
                offset: 0,
                length: gf.data.len(),
            };
            if Self::start_sequence(&gf.data, cur).is_none() {
                Self::skip_to_next_nal_or_end(&gf.data, &mut cur);
            }
            if self.is_access_unit_delimiter(&gf.data, cur) {
                Self::skip_to_next_nal_or_end(&gf.data, &mut cur);
            }
            let mut sei = cur.offset..cur.offset;
            while self.is_sei_nal(&gf.data, cur) {
                Self::skip_to_next_nal_or_end(&gf.data, &mut cur);
            }
            sei.end = cur.offset;
            if self.is_idr_frame_start(&gf.data, cur) {
                self.process_avc_hevc_payload_slow(&gf.data, cur, sei);
            } else {
                let mut had_pps = false;
                if self.is_picture_parameter_set_nal(&gf.data, cur) {
                    had_pps = true;
                    if !sei.is_empty() {
                        self.queue_fragment(&gf.data[sei]);
                    }
                    Self::skip_to_next_nal_or_end(&gf.data, &mut cur);
                } else {
                    cur.length += cur.offset - sei.start;
                    cur.offset = sei.start;
                }
                if !had_pps && cur.offset == 0 && cur.length == gf.data.len() && self.data.is_empty()
                {
                    self.queue_owned_fragment(&mut gf.data);
                } else {
                    self.queue_fragment(&gf.data[cur.offset..cur.offset + cur.length]);
                }
            }
        } else if self.data.is_empty() {
            self.queue_owned_fragment(&mut gf.data);
        } else {
            self.queue_fragment(&gf.data);
        }
        self.decoding_frame = false;
        self.next_frame_number = frame_index.wrapping_add(1);
        if self.waiting_for_idr_frame || self.waiting_for_ref_inval_frame {
            if self.waiting_for_idr_frame {
                if self.waiting_for_next_successful_frame {
                    io.sink.signal(VideoSignal::RequestIdr);
                }
            } else {
                self.detected_frame_loss(io, frame_index);
            }
            self.waiting_for_next_successful_frame = false;
            if self.decoder_overflow && self.waiting_for_idr_frame {
                self.drop_frame_state_for_decoder(io);
            } else {
                self.drop_frame_state(io);
            }
            return;
        }
        if self.drop_state_pending {
            if !self.buffers.is_empty() && self.frame_type == FrameType::Idr {
                self.drop_state_pending = false;
            } else {
                self.drop_frame_state(io);
                return;
            }
        }
        self.reassemble_frame(
            frame_index,
            extra_flags & NV_VIDEO_PACKET_EXTRA_FLAG_LTR_FRAME != 0,
            io,
        );
    }

    /// `queueRtpPacket`: consumes a data packet in frame order.
    pub(super) fn queue_rtp_packet<S: VideoSink>(&mut self, packet: Packet, io: &mut Io<S>) {
        if self.records {
            self.queue_pyrowave_packet(&packet, io);
        } else {
            let offset = packet.data_offset();
            self.process_rtp_payload(
                &packet.buf[offset..packet.len],
                packet.receive_time_us,
                packet.presentation_time_us,
                packet.rtp_timestamp,
                io,
            );
        }
        io.pools.recycle_packet(packet.buf);
    }

    /// Whether [`Self::process_rtp_payload`] would only build the frame from `video`: no
    /// signal, no statistic, no drop and not the frame's end. Such a packet can be processed
    /// before the rest of its frame arrived and taken back with [`Self::rewind`].
    fn is_quiet(&self, video: &[u8]) -> bool {
        let stream_packet_index = (le32(video, 0) >> 8) & 0xFF_FFFF;
        let frame_index = le32(video, 4);
        let flags = video[8];
        let block = (video[11] >> 4) & 0x3;
        let last_block = (video[11] >> 6) & 0x3;
        if is_before32(frame_index, self.next_frame_number) {
            return true;
        }
        let expected_index = self.last_packet_in_stream.wrapping_add(1) & 0xFF_FFFF;
        if is_before24(stream_packet_index, expected_index)
            || (flags & FLAG_SOF == 0 && stream_packet_index != expected_index)
            || (flags & FLAG_EOF != 0 && block == last_block)
        {
            return false;
        }
        let marker = flags & !FLAG_CONTAINS_PIC_DATA;
        let first_packet = (marker == (FLAG_SOF | FLAG_EOF) || marker == FLAG_SOF) && block == 0;
        if first_packet {
            let length = video.len() - NV_VIDEO_PACKET_SIZE;
            if is_before32(self.next_frame_number, frame_index)
                || (length > 0 && length < 4 && self.waiting_for_ref_inval_frame)
            {
                return false;
            }
        }
        true
    }

    /// Processes a data packet of a block that completed before its frame's last block, if
    /// that only builds the frame ([`Self::is_quiet`]); the RTP queue keeps the packet so that
    /// [`Self::rewind`] can take it back. Returns whether it was processed.
    pub(super) fn queue_ahead<S: VideoSink>(&mut self, packet: &Packet, io: &mut Io<S>) -> bool {
        let offset = packet.data_offset();
        let video = &packet.buf[offset..packet.len];
        if !self.is_quiet(video) {
            return false;
        }
        if self.ahead == 0 {
            self.rewind_to = Rewind {
                data_len: self.data.len(),
                buffers_len: self.buffers.len(),
                waiting_for_next_successful_frame: self.waiting_for_next_successful_frame,
                waiting_for_idr_frame: self.waiting_for_idr_frame,
                waiting_for_ref_inval_frame: self.waiting_for_ref_inval_frame,
                last_packet_in_stream: self.last_packet_in_stream,
                decoding_frame: self.decoding_frame,
                frame_type: self.frame_type,
                frame_after_invalidation: self.frame_after_invalidation,
                last_packet_payload_length: self.last_packet_payload_length,
                synthetic_pts_base_us: self.synthetic_pts_base_us,
                frame_host_processing_latency: self.frame_host_processing_latency,
                first_packet_receive_time_us: self.first_packet_receive_time_us,
                first_packet_presentation_time: self.first_packet_presentation_time,
                first_packet_rtp_timestamp: self.first_packet_rtp_timestamp,
                frame_capture_start_host_us: self.frame_capture_start_host_us,
            };
        }
        self.process_rtp_payload(
            video,
            packet.receive_time_us,
            packet.presentation_time_us,
            packet.rtp_timestamp,
            io,
        );
        self.ahead += 1;
        true
    }

    /// The packets processed ahead of the frame's last block.
    pub(super) fn ahead(&self) -> usize {
        self.ahead
    }

    /// The frame's last block is here: the packets processed ahead stay processed.
    pub(super) fn take_ahead(&mut self) -> usize {
        std::mem::take(&mut self.ahead)
    }

    /// Takes back the packets processed ahead, leaving the state as if they never came: the
    /// frame was lost, or recovery changed before its last block.
    pub(super) fn rewind(&mut self) {
        if std::mem::take(&mut self.ahead) == 0 {
            return;
        }
        let r = self.rewind_to;
        self.data.truncate(r.data_len);
        self.buffers.truncate(r.buffers_len);
        self.waiting_for_next_successful_frame = r.waiting_for_next_successful_frame;
        self.waiting_for_idr_frame = r.waiting_for_idr_frame;
        self.waiting_for_ref_inval_frame = r.waiting_for_ref_inval_frame;
        self.last_packet_in_stream = r.last_packet_in_stream;
        self.decoding_frame = r.decoding_frame;
        self.frame_type = r.frame_type;
        self.frame_after_invalidation = r.frame_after_invalidation;
        self.last_packet_payload_length = r.last_packet_payload_length;
        self.synthetic_pts_base_us = r.synthetic_pts_base_us;
        self.frame_host_processing_latency = r.frame_host_processing_latency;
        self.first_packet_receive_time_us = r.first_packet_receive_time_us;
        self.first_packet_presentation_time = r.first_packet_presentation_time;
        self.first_packet_rtp_timestamp = r.first_packet_rtp_timestamp;
        self.frame_capture_start_host_us = r.frame_capture_start_host_us;
    }
}
