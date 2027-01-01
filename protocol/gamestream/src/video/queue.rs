//! The RTP video queue: collects each FEC block of a frame, recovers missing data shards from
//! parity, and passes completed frames to the depacketizer in sequence order. Port of
//! `RtpVideoQueue.c` and Nightjar's `android_rtp_video.c` (PyroWave records keep the data
//! of incomplete blocks).
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) to start over at
//! another picture.

use super::depacketizer::Depacketizer;
use super::{
    FLAG_CONTAINS_PIC_DATA, FLAG_EOF, FLAG_SOF, FecBlock, FecStatus, Io, NV_VIDEO_PACKET_SIZE,
    Packet, VideoConfig, VideoSignal, VideoSink, is_before16, is_before32, le32, rtp_data_offset,
};
use crate::fec::ReedSolomon;
use nightjar_policy::reanchor_gate::REANCHOR_FREEZE_MAX_MS;

/// Control message type of [`FecStatus`] reports.
pub const FEC_STATUS_TYPE: u16 = 0x5502;

/// No speculative RFI for 5 minutes after a wrong loss prediction. Reordering alone starts no
/// cooldown: the grace before a prediction already absorbs it. Measured on arrival times, since
/// a host may leave the RTP timestamps at zero.
const SPECULATIVE_RFI_COOLDOWN_PERIOD_US: u64 = 300_000_000;

/// Monotonically unwraps 32-bit 90 kHz RTP timestamps into a continuous 64-bit tick epoch so
/// crossing the ~13.25-hour `2^32` boundary does not wrap PTS to zero, while single corrupted
/// datagrams with wild timestamps cannot poison the epoch.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RtpTimestampUnwrapper {
    base_epoch: u64,
    confirmed: Option<u32>,
    pending_jump: Option<u32>,
}

impl RtpTimestampUnwrapper {
    /// Normal frame-to-frame forward or backward-OOS window (~60 s at 90 kHz).
    const WINDOW_TICKS: u32 = 60 * 90_000;
    /// Epoch-wrap forward bound (half the 32-bit range = ~6.62 h): distinguishes real
    /// progression across `2^32` from backward jumps or recovering after a corrupt initial packet.
    const HALF_RANGE_TICKS: u32 = 0x8000_0000;
    const EPOCH_TICKS: u64 = 1u64 << 32;

    pub(super) fn unwrap_us(&mut self, rtp: u32) -> u64 {
        let ticks = match self.confirmed {
            None => {
                self.confirmed = Some(rtp);
                u64::from(rtp)
            }
            Some(last) => {
                let forward = rtp.wrapping_sub(last);
                let backward = last.wrapping_sub(rtp);
                if forward <= Self::WINDOW_TICKS {
                    if rtp < last {
                        self.base_epoch = self.base_epoch.saturating_add(Self::EPOCH_TICKS);
                    }
                    self.confirmed = Some(rtp);
                    self.pending_jump = None;
                    self.base_epoch + u64::from(rtp)
                } else if backward <= Self::WINDOW_TICKS && (self.base_epoch > 0 || rtp <= last) {
                    // Backward OOS within window: if it straddled `2^32` below `last`, project into
                    // the preceding epoch without lowering `confirmed` or `base_epoch`.
                    self.pending_jump = None;
                    let epoch = if rtp > last {
                        self.base_epoch.saturating_sub(Self::EPOCH_TICKS)
                    } else {
                        self.base_epoch
                    };
                    epoch + u64::from(rtp)
                } else if self.pending_jump.is_some_and(|jump| {
                    rtp.wrapping_sub(jump) <= Self::WINDOW_TICKS
                        || jump.wrapping_sub(rtp) <= Self::WINDOW_TICKS
                }) {
                    // Two consecutive packets agree on a long pause/jump: commit the new anchor.
                    if rtp < last && forward < Self::HALF_RANGE_TICKS {
                        self.base_epoch = self.base_epoch.saturating_add(Self::EPOCH_TICKS);
                    }
                    self.confirmed = Some(rtp);
                    self.pending_jump = None;
                    self.base_epoch + u64::from(rtp)
                } else {
                    // Isolated outlier / corrupted RTP timestamp: preserve current epoch anchor.
                    self.pending_jump = Some(rtp);
                    self.base_epoch + u64::from(rtp)
                }
            }
        };
        ((u128::from(ticks) * 1000) / 90) as u64
    }
}

pub(super) struct RtpQueue {
    pending: Vec<Packet>,
    completed: Vec<Packet>,

    buffer_first_recv_time_us: u64,
    buffer_lowest_seq: u16,
    buffer_highest_seq: u16,
    buffer_first_parity_seq: u16,
    buffer_data_packets: u32,
    buffer_parity_packets: u32,
    received_data_packets: u32,
    received_parity_packets: u32,
    received_highest_seq: u16,
    fec_percentage: u32,
    next_contiguous_seq: u16,
    missing_packets: u32,
    use_fast_queue_path: bool,
    /// One bit per offset for packets after the first gap. The largest block has
    /// 3,632 data and parity packets.
    seen: [u64; 57],
    /// High-water mark of `seen` words touched by the current block, cleared on the next.
    seen_words: usize,
    /// For early chunks after a gap, map data packet offsets to their indices in `pending`
    /// (`u16::MAX` if absent). The in-order prefix has already been forwarded.
    pending_slot: Vec<u16>,
    /// The pending block's first timestamp and its presentation time.
    block_timestamp: u32,
    block_presentation_us: u64,
    rtp_unwrap: RtpTimestampUnwrapper,
    /// A speculative invalidation has gone out for this frame. Until it completes
    /// or is retired, no confirmed drop has armed the session's IDR backstop.
    rfi_retry_us: Option<u64>,
    /// Arrival time of the first over-budget gap in this block.
    gap_since_us: Option<u64>,
    /// PyroWave records: arrival time of the packet that showed the frame's last one to be in
    /// while others were still missing. Only a packet overtaken on the way can fill those holes.
    tail_since_us: Option<u64>,

    current_frame: u32,

    current_block: u8,
    last_block: u8,

    /// When the last frame completed although it was predicted lost, while its cooldown runs.
    wrong_prediction_us: Option<u64>,

    packet_size: usize,
    pub(super) rfi: bool,
    records: bool,
    /// Records go to the depacketizer as their packets arrive instead of when the frame
    /// completes ([`VideoConfig::early_chunks`]).
    early: bool,
    /// Data packets of the pending block already given to the depacketizer: the run from the
    /// block's first packet with no hole. They stay pending for FEC recovery.
    forwarded: u32,
    /// Blocks of a conventional frame go to the depacketizer as they complete instead of all
    /// at its last block ([`Self::queue_completed_ahead`]).
    process_ahead: bool,

    /// FEC recovery's code and scratch, kept so that recovering a block allocates nothing.
    fec: Option<ReedSolomon>,
    fec_missing: Vec<bool>,
    fec_shards: Vec<Box<[u8]>>,
    fec_staged: Vec<Packet>,
}

impl RtpQueue {
    pub(super) fn new(config: &VideoConfig) -> Self {
        Self {
            pending: Vec::new(),
            completed: Vec::new(),
            buffer_first_recv_time_us: 0,
            buffer_lowest_seq: 0,
            buffer_highest_seq: 0,
            buffer_first_parity_seq: 0,
            buffer_data_packets: 0,
            buffer_parity_packets: 0,
            received_data_packets: 0,
            received_parity_packets: 0,
            received_highest_seq: 0,
            fec_percentage: 0,
            next_contiguous_seq: 0,
            missing_packets: 0,
            use_fast_queue_path: false,
            seen: [0; 57],
            seen_words: 0,
            pending_slot: Vec::new(),
            block_timestamp: 0,
            block_presentation_us: 0,
            rtp_unwrap: RtpTimestampUnwrapper::default(),
            rfi_retry_us: None,
            gap_since_us: None,
            tail_since_us: None,
            current_frame: 1,
            current_block: 0,
            last_block: 0,
            wrong_prediction_us: None,
            packet_size: config.packet_size,
            rfi: config.rfi,
            records: config.pyrowave_records,
            early: config.pyrowave_records && config.early_chunks,
            forwarded: 0,
            process_ahead: !config.pyrowave_records,
            fec: None,
            fec_missing: Vec::new(),
            fec_shards: Vec::new(),
            fec_staged: Vec::new(),
        }
    }

    pub(super) fn current_frame_number(&self) -> u32 {
        self.current_frame
    }

    pub(super) fn recovery_deadline_us(&self) -> Option<u64> {
        let after_grace = |since: u64| since.saturating_add(super::REORDER_GRACE_US);
        self.rfi_retry_us
            .or_else(|| self.gap_since_us.map(after_grace))
            .into_iter()
            .chain(self.tail_since_us.map(after_grace))
            .min()
    }

    /// A later block can overtake the current block's tail, or even its
    /// entire first shard. Trailing parity for an already submitted block
    /// must never start a wait.
    pub(super) fn would_retire_block(&self, pkt: &[u8]) -> bool {
        let offset = rtp_data_offset(pkt[0]);
        if pkt.len() < offset + NV_VIDEO_PACKET_SIZE {
            return false;
        }
        let frame = le32(pkt, offset + 4);
        if frame == self.current_frame {
            return (pkt[offset + 11] >> 4) & 3 > self.current_block;
        }
        (!self.pending.is_empty() || self.current_block != 0)
            && is_before32(self.current_frame, frame)
    }

    /// When the latest block began and how many of its packets came.
    pub(super) fn progress(&self) -> (u64, u32) {
        (
            self.buffer_first_recv_time_us,
            self.received_data_packets + self.received_parity_packets,
        )
    }

    /// Goes on at `frame`, whatever was queued.
    pub(super) fn restart_at<S: VideoSink>(
        &mut self,
        frame: u32,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        self.purge_pending(io);
        self.purge_completed(depacketizer, io);
        self.current_frame = frame;
        self.current_block = 0;
        self.rfi_retry_us = None;
    }

    /// Whether `pkt` is the first packet of its picture.
    pub(super) fn starts_picture(pkt: &[u8]) -> bool {
        let offset = rtp_data_offset(pkt[0]);
        (pkt[offset + 11] >> 4) & 3 == 0 && le32(pkt, offset + 12) & 0x3F_F000 == 0
    }

    /// The previous behaviour, every block of a frame processed at its last, for comparison.
    #[cfg(test)]
    pub(super) fn set_process_ahead(&mut self, on: bool) {
        self.process_ahead = on && !self.records;
    }

    fn purge_pending<S: VideoSink>(&mut self, io: &mut Io<S>) {
        self.gap_since_us = None;
        self.tail_since_us = None;
        for packet in self.pending.drain(..) {
            io.pools.recycle_packet(packet.buf);
        }
    }

    fn purge_completed<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        depacketizer.rewind();
        for packet in self.completed.drain(..) {
            io.pools.recycle_packet(packet.buf);
        }
    }

    /// `notifyOrdinaryFrameLost`: with PyroWave records a lost frame still decodes partially.
    fn notify_frame_lost<S: VideoSink>(
        &self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
        frame: u32,
    ) {
        if !self.records {
            let reported = self.rfi_retry_us.is_some() && frame == self.current_frame;
            depacketizer.notify_frame_lost(frame, reported, io);
        }
    }

    fn lose_frame<S: VideoSink>(
        &mut self,
        frame: u32,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        self.purge_pending(io);
        self.purge_completed(depacketizer, io);
        self.notify_frame_lost(depacketizer, io, frame);
        self.current_frame = frame.wrapping_add(1);
        self.current_block = 0;
        self.rfi_retry_us = None;
    }

    fn report_fec_status<S: VideoSink>(&self, io: &mut Io<S>) {
        io.sink.signal(VideoSignal::FecStatus(FecStatus {
            frame_index: self.current_frame,
            highest_received_sequence: self.received_highest_seq,
            next_contiguous_sequence: self.next_contiguous_seq,
            missing_before_highest: self.missing_packets as u16,
            total_data_packets: self.buffer_data_packets as u16,
            total_parity_packets: self.buffer_parity_packets as u16,
            received_data_packets: self.received_data_packets as u16,
            received_parity_packets: self.received_parity_packets as u16,
            fec_percentage: self.fec_percentage as u8,
            block_index: self.current_block,
            block_count: self.last_block + 1,
        }));
    }

    /// Hands the pending block's counters to the FEC report as it finishes: `unrecovered` when
    /// it ends without completing (`FecTally::block` counts them).
    fn finish_fec_block<S: VideoSink>(&self, io: &mut Io<S>, unrecovered: bool) {
        io.sink.signal(VideoSignal::FecBlock(FecBlock {
            frame: self.current_frame,
            block_index: self.current_block,
            block_count: self.last_block + 1,
            data_shards: self.buffer_data_packets,
            parity_shards: self.buffer_parity_packets,
            arrived_shards: self.received_data_packets + self.received_parity_packets,
            missing_shards: self.missing_packets,
            unrecovered,
        }));
    }

    /// Adds a packet to the pending block; hands it back if it duplicates a queued one.
    #[inline(always)]
    fn queue_packet(&mut self, mut packet: Packet, is_parity: bool) -> Result<(), Packet> {
        let offset = usize::from(packet.seq.wrapping_sub(self.buffer_lowest_seq));
        if self.use_fast_queue_path && packet.seq == self.next_contiguous_seq {
            self.next_contiguous_seq = packet.seq.wrapping_add(1);
        } else {
            // The contiguous prefix needs no bitmap entries. Its end stops moving at
            // the first gap, so use the bitmap only for the rest of the block.
            let prefix = self
                .next_contiguous_seq
                .wrapping_sub(self.buffer_lowest_seq);
            if offset < usize::from(prefix) {
                return Err(packet);
            }
            let word = offset / 64;
            let bit = 1u64 << (offset % 64);
            if let Some(w) = self.seen.get_mut(word) {
                if *w & bit != 0 {
                    return Err(packet);
                }
                *w |= bit;
                self.seen_words = self.seen_words.max(word + 1);
            }
            self.use_fast_queue_path = false;
        }

        packet.is_parity = is_parity;
        // All packets of a block share the timestamp: divide once per block, when the first
        // arrives (a recovered packet takes the head's timestamp, so it matches too).
        if self.pending.is_empty() {
            self.block_presentation_us = self.rtp_unwrap.unwrap_us(packet.rtp_timestamp);
            self.block_timestamp = packet.rtp_timestamp;
        }
        packet.presentation_time_us = if packet.rtp_timestamp == self.block_timestamp {
            self.block_presentation_us
        } else {
            self.rtp_unwrap.unwrap_us(packet.rtp_timestamp)
        };

        if self.wrong_prediction_us.is_some_and(|at| {
            packet.receive_time_us > at.saturating_add(SPECULATIVE_RFI_COOLDOWN_PERIOD_US)
        }) {
            self.wrong_prediction_us = None;
        }

        // The depacketizer uses a single receive time for the whole block.
        packet.receive_time_us = self.buffer_first_recv_time_us;
        let slot = self.pending.len();
        self.pending.push(packet);
        if self.early && !self.use_fast_queue_path && !is_parity && offset < self.pending_slot.len()
        {
            self.pending_slot[offset] = slot as u16;
        }
        Ok(())
    }

    /// Check once the read is drained. Any gap, even one overtaken by parity, can
    /// be reordering across reads. The first over-budget gap starts a fixed grace.
    pub(super) fn predict_loss<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
        grace_us: u64,
    ) {
        if self.rfi_retry_us.is_some_and(|due| io.now_us >= due) {
            // Neither late data nor a repair frame answered the invalidation.
            // Confirm the loss once so the normal backstop owns further retries.
            if !self.pending.is_empty() {
                self.report_fec_status(io);
                self.finish_fec_block(io, true);
            }
            self.lose_frame(self.current_frame, depacketizer, io);
            io.sink.signal(VideoSignal::RequestIdr);
            return;
        }
        let Some(since) = self.gap_since_us else {
            return;
        };
        // A decoder change can retire RFI between datagrams of this read.
        if !self.rfi {
            self.gap_since_us = None;
            return;
        }
        if io.now_us.saturating_sub(since) < grace_us {
            return;
        }
        self.gap_since_us = None;
        if !self.records && depacketizer.predict_frame_loss(self.current_frame, io) {
            self.rfi_retry_us = Some(io.now_us.saturating_add(REANCHOR_FREEZE_MAX_MS * 1000));
        }
    }

    /// Parity covers whole RTP packets. A tunnel can cap them below the negotiated size.
    /// Only the final data shard may arrive short. Never infer the stride from that tail.
    fn recovery_size(&self) -> Option<usize> {
        let offset = self.pending.first()?.data_offset();
        let last = self.buffer_first_parity_seq.wrapping_sub(1);
        let mut full = None;
        let mut tail = 0;
        let mut has_full_data = false;
        for packet in &self.pending {
            if packet.data_offset() != offset || packet.len > offset + self.packet_size {
                return None;
            }
            if packet.seq == last && self.current_block == self.last_block {
                tail = packet.len;
                continue;
            }
            if packet.len <= offset + NV_VIDEO_PACKET_SIZE
                || *full.get_or_insert(packet.len) != packet.len
            {
                return None;
            }
            has_full_data |= !packet.is_parity;
        }
        let width = full?;
        // When only parity and possibly a short final shard survived, nothing
        // on the wire corroborates the stride of a missing interior shard.
        // Accept the negotiated size or one of the host's four tunnel caps
        // (IPv6/IPv4, with/without the 32-byte encryption envelope). A lone
        // final shard has no interior stride and may itself be short.
        let payload = width - offset;
        if !has_full_data
            && (self.buffer_data_packets > 1 || self.current_block != self.last_block)
            && payload != self.packet_size
            && !matches!(payload, 1264 | 1280 | 1296 | 1312)
        {
            return None;
        }
        (tail <= width).then_some(width)
    }

    /// Returns 0 once the block is complete, recovering missing data shards when enough
    /// packets arrived.
    fn reconstruct_frame<S: VideoSink>(&mut self, io: &mut Io<S>) -> i32 {
        if self.pending.len() < self.buffer_data_packets as usize {
            // Without parity a late packet is indistinguishable from a loss. With it,
            // remember when the first gap exceeded what this block could repair.
            if self.rfi
                && self.rfi_retry_us.is_none()
                && self.wrong_prediction_us.is_none()
                && self.buffer_parity_packets > 0
                && self.missing_packets > self.buffer_parity_packets
            {
                self.gap_since_us.get_or_insert(io.now_us);
            } else {
                self.gap_since_us = None;
            }
            return -1;
        }
        if self.received_data_packets == self.buffer_data_packets {
            return 0;
        }

        let Some(receive_size) = self.recovery_size() else {
            // These parity bytes cannot repair the gap. A late original still
            // gets the usual grace before asking the host for a replacement.
            if self.rfi && self.rfi_retry_us.is_none() && !self.records {
                self.gap_since_us.get_or_insert(io.now_us);
            }
            return -1;
        };
        let (data, parity) = (
            self.buffer_data_packets as usize,
            self.buffer_parity_packets as usize,
        );
        let renewed = match &mut self.fec {
            Some(rs) => rs.renew(data, parity),
            fec @ None => {
                *fec = ReedSolomon::new(data, parity);
                fec.is_some()
            }
        };
        let Some(rs) = self.fec.as_ref().filter(|_| renewed) else {
            return -3;
        };

        let total = (self.buffer_data_packets + self.buffer_parity_packets) as usize;
        self.fec_missing.clear();
        self.fec_missing.resize(total, true);
        // Empty boxes hold no memory.
        self.fec_shards.clear();
        self.fec_shards.resize_with(total, Box::default);
        for packet in &mut self.pending {
            let index = packet.seq.wrapping_sub(self.buffer_lowest_seq) as usize;
            self.fec_missing[index] = false;
            packet.buf[packet.len..receive_size].fill(0);
            self.fec_shards[index] = std::mem::take(&mut packet.buf);
        }
        let data_packets = self.buffer_data_packets as usize;
        for (shard, &missing) in self.fec_shards[..data_packets]
            .iter_mut()
            .zip(&self.fec_missing[..data_packets])
        {
            if missing {
                *shard = io.pools.packet();
            }
        }

        let decoded = rs.decode(&mut self.fec_shards, &self.fec_missing, receive_size);
        let mut ret = if decoded.is_ok() { 0 } else { -1 };

        // Report the final FEC status of a block that needed recovery.
        self.report_fec_status(io);

        for packet in &mut self.pending {
            let index = packet.seq.wrapping_sub(self.buffer_lowest_seq) as usize;
            packet.buf = std::mem::take(&mut self.fec_shards[index]);
        }

        let head_header = self.pending[0].buf[0];
        let head_timestamp = self.pending[0].rtp_timestamp;
        self.fec_staged.clear();
        for index in 0..data_packets {
            if !self.fec_missing[index] {
                continue;
            }
            let buf = std::mem::take(&mut self.fec_shards[index]);
            if ret != 0 {
                io.pools.recycle_packet(buf);
                continue;
            }
            let mut recovered = Packet {
                buf,
                len: 0,
                seq: (index as u16).wrapping_add(self.buffer_lowest_seq),
                rtp_timestamp: head_timestamp,
                receive_time_us: 0,
                presentation_time_us: 0,
                is_parity: false,
            };
            recovered.buf[0] = head_header;
            let offset = recovered.data_offset();
            recovered.buf[offset + 4..offset + 8]
                .copy_from_slice(&self.current_frame.to_le_bytes());
            recovered.buf[offset + 11] = ((self.last_block << 2) | self.current_block) << 4;
            let flags = recovered.buf[offset + 8];
            // Reject recovered packets that cannot be part of this block.
            let corrupt = (index == 0 && flags & FLAG_SOF == 0)
                || (index == data_packets - 1 && flags & FLAG_EOF == 0)
                || (index > 0 && index < data_packets - 1 && flags & FLAG_CONTAINS_PIC_DATA == 0)
                || flags & !(FLAG_SOF | FLAG_EOF | FLAG_CONTAINS_PIC_DATA) != 0;
            if corrupt {
                ret = -1;
                io.pools.recycle_packet(recovered.buf);
                continue;
            }
            recovered.len = receive_size;
            self.fec_staged.push(recovered);
        }
        if ret != 0 {
            for packet in self.fec_staged.drain(..) {
                io.pools.recycle_packet(packet.buf);
            }
            return -1;
        }
        let mut staged = std::mem::take(&mut self.fec_staged);
        for recovered in staged.drain(..) {
            io.stats.packets_recovered += 1;
            if let Err(packet) = self.queue_packet(recovered, false) {
                io.pools.recycle_packet(packet.buf);
            }
        }
        self.fec_staged = staged;
        ret
    }

    /// Gives the depacketizer the pending block's data packets that arrived in order and are
    /// not in a hole, so it can pass them on while the rest of the block is still in flight.
    /// `arrived` is the data packet just queued: only it can extend the run, so a packet behind
    /// a hole costs nothing, and the pending list is searched only while packets that arrived
    /// out of order are waiting for the hole to fill.
    fn forward_ready<S: VideoSink>(
        &mut self,
        arrived: u16,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        if arrived != self.buffer_lowest_seq.wrapping_add(self.forwarded as u16) {
            return;
        }
        // In-order arrival is the last one queued.
        let mut index = self.pending.len() - 1;
        loop {
            let packet = &self.pending[index];
            depacketizer.queue_early_packet(packet, io);
            self.forwarded += 1;
            let next_offset = self.forwarded as usize;
            if next_offset >= self.received_data_packets as usize
                || next_offset >= self.pending_slot.len()
            {
                return;
            }
            let slot = self.pending_slot[next_offset];
            if slot == u16::MAX {
                return;
            }
            index = usize::from(slot);
        }
    }

    /// Complete blocks are permutations of the data offsets. Each swap puts one
    /// packet in its final slot without comparing or moving the ordered prefix.
    fn order_data_packets(&mut self) {
        let lowest = self.buffer_lowest_seq;
        let offset = |p: &Packet| usize::from(p.seq.wrapping_sub(lowest));
        let packets = &mut self.pending;
        if packets.len() != self.buffer_data_packets as usize {
            // Incomplete PyroWave blocks retain their gaps.
            packets.sort_unstable_by_key(offset);
            return;
        }
        let mut i = usize::from(self.next_contiguous_seq.wrapping_sub(lowest));
        while i < packets.len() {
            let target = offset(&packets[i]);
            if target == i {
                i += 1;
            } else if target >= packets.len() || offset(&packets[target]) == target {
                // Out-of-range or duplicate offsets cannot make progress.
                packets.sort_unstable_by_key(offset);
                return;
            } else {
                packets.swap(i, target);
            }
        }
    }

    /// Moves the block's data packets to the completed list in sequence order and drops the
    /// parity packets. With early records the packets not yet forwarded go straight on to the
    /// depacketizer, so the envelope stays in packet order across blocks.
    fn stage_complete_fec_block<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        if self.received_parity_packets > 0 {
            self.pending.retain_mut(|packet| {
                if packet.is_parity {
                    io.pools.recycle_packet(std::mem::take(&mut packet.buf));
                }
                !packet.is_parity
            });
        }
        if !self.use_fast_queue_path {
            self.order_data_packets();
        }
        if self.early {
            let forwarded = std::mem::take(&mut self.forwarded) as usize;
            let mut packets = self.pending.drain(..);
            for packet in packets.by_ref().take(forwarded) {
                io.pools.recycle_packet(packet.buf);
            }
            for packet in packets {
                depacketizer.queue_rtp_packet(packet, io);
            }
        } else if self.completed.is_empty() {
            // Most frames fit in one block. Hand over its allocation intact.
            std::mem::swap(&mut self.completed, &mut self.pending);
        } else {
            self.completed.append(&mut self.pending);
        }
    }

    fn submit_completed_frame<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        let ahead = depacketizer.take_ahead();
        // Room for the rest of the frame up front (records add 8 bytes per packet).
        depacketizer.reserve((self.completed.len() - ahead) * (self.packet_size + 8) + 4);
        for (index, packet) in self.completed.drain(..).enumerate() {
            if index < ahead {
                io.pools.recycle_packet(packet.buf);
            } else {
                depacketizer.queue_rtp_packet(packet, io);
            }
        }
    }

    /// Processes the completed blocks of a frame whose last block is still to come, so that
    /// the last block's packets are all that remain when it completes. They stay in the
    /// completed list until then: a lost frame or a recovery change rewinds the depacketizer
    /// ([`Depacketizer::rewind`]) and the frame is processed again or dropped as before.
    fn queue_completed_ahead<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        if !self.process_ahead {
            return;
        }
        let start = depacketizer.ahead();
        if start == 0 {
            // Room for the whole frame, guessed from the blocks so far.
            let blocks = usize::from(self.last_block) + 1;
            let done = usize::from(self.current_block);
            depacketizer.reserve(self.completed.len() * blocks / done * self.packet_size + 4);
        }
        for packet in &self.completed[start..] {
            if !depacketizer.queue_ahead(packet, io) {
                break;
            }
        }
    }

    /// Ends an incomplete PyroWave block. Every data packet of it is kept: the records survive
    /// holes.
    fn close_records_block<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) {
        self.report_fec_status(io);
        self.finish_fec_block(io, true);
        self.stage_complete_fec_block(depacketizer, io);
    }

    /// Passes a PyroWave frame on with the packets it has, `grace_us` after its last one arrived,
    /// and says whether it did. Waiting for the next frame to end it cost a game at half the
    /// stream's rate about 8 ms for every frame that lost a packet. A frame that lost its very
    /// last packet still waits: nothing tells that from one still being sent.
    pub(super) fn finish_overdue_records<S: VideoSink>(
        &mut self,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
        grace_us: u64,
    ) -> bool {
        if self
            .tail_since_us
            .is_none_or(|since| io.now_us.saturating_sub(since) < grace_us)
        {
            return false;
        }
        self.tail_since_us = None;
        self.close_records_block(depacketizer, io);
        self.submit_completed_frame(depacketizer, io);
        depacketizer.finish_pyrowave_frame(io);
        self.current_frame = self.current_frame.wrapping_add(1);
        self.current_block = 0;
        true
    }

    /// Skip a buffer checkout and copy for packets `add_packet` would reject, including
    /// the trailing parity of a delivered PyroWave block. Feedback has already counted them.
    pub(super) fn rejects_datagram(&self, datagram: &[u8]) -> bool {
        if datagram.is_empty() {
            return false;
        }
        let offset = rtp_data_offset(datagram[0]);
        if datagram.len() < offset + NV_VIDEO_PACKET_SIZE {
            return true;
        }
        let frame = le32(datagram, offset + 4);
        let block = (datagram[offset + 11] >> 4) & 3;
        if frame != self.current_frame {
            // At exactly half the frame number range both directions compare as old.
            // Keep the existing lookahead decision for records in that ambiguous case.
            return is_before32(frame, self.current_frame)
                && !(self.records && is_before32(self.current_frame, frame));
        }
        if block != self.current_block {
            return block < self.current_block;
        }
        if !self.pending.is_empty() {
            let seq = u16::from_be_bytes([datagram[2], datagram[3]]);
            return is_before16(seq.into(), self.next_contiguous_seq.into());
        }
        false
    }

    /// Queue a packet or return it for recycling. PyroWave keeps the available
    /// records when the stream advances past an incomplete block.
    pub(super) fn add_packet<S: VideoSink>(
        &mut self,
        packet: Packet,
        depacketizer: &mut Depacketizer,
        io: &mut Io<S>,
    ) -> Result<(), Packet> {
        let offset = packet.data_offset();
        if packet.len < offset + NV_VIDEO_PACKET_SIZE {
            return Err(packet);
        }
        let frame = le32(&packet.buf, offset + 4);
        let fec_info = le32(&packet.buf, offset + 12);
        let blocks = packet.buf[offset + 11];

        let fec_index = (fec_info & 0x3F_F000) >> 12;
        let block = (blocks >> 4) & 0x3;

        if is_before32(frame, self.current_frame)
            || (frame == self.current_frame && block < self.current_block)
        {
            return Err(packet);
        }

        if self.records && (frame != self.current_frame || block != self.current_block) {
            if !self.pending.is_empty() {
                self.close_records_block(depacketizer, io);
            }
            if frame != self.current_frame {
                self.submit_completed_frame(depacketizer, io);
                depacketizer.finish_pyrowave_frame(io);
            }
            self.current_frame = frame;
            self.current_block = block;
        }
        if !self.pending.is_empty() && frame == self.current_frame && block == self.current_block {
            if is_before16(packet.seq.into(), self.next_contiguous_seq.into()) {
                return Err(packet);
            }
        } else {
            // Start a new block after a delivery or when the next block overtakes this one.
            if !self.pending.is_empty() {
                self.report_fec_status(io);
                self.finish_fec_block(io, true);
                // Losing one block loses the rest of its frame.
                if self.last_block != 0 && self.current_frame == frame {
                    self.lose_frame(self.current_frame, depacketizer, io);
                    return Err(packet);
                }
            }

            // A block must continue the current frame or start the next frame at block 0.
            let expected = if self.current_frame == frame {
                self.current_block
            } else {
                0
            };
            if block != expected {
                self.lose_frame(frame, depacketizer, io);
                return Err(packet);
            }

            self.purge_pending(io);
            if self.current_frame != frame {
                self.purge_completed(depacketizer, io);
                self.notify_frame_lost(depacketizer, io, frame.wrapping_sub(1));
                self.rfi_retry_us = None;
            }

            self.current_frame = frame;
            io.stats.newest_frame = frame;
            io.sink.signal(VideoSignal::FrameSeen { frame });

            self.buffer_first_recv_time_us = packet.receive_time_us;
            self.buffer_lowest_seq = packet.seq.wrapping_sub(fec_index as u16);
            self.next_contiguous_seq = self.buffer_lowest_seq;
            self.received_data_packets = 0;
            self.received_parity_packets = 0;
            self.forwarded = 0;
            self.received_highest_seq = 0;
            self.missing_packets = 0;
            self.use_fast_queue_path = true;
            self.seen[..self.seen_words].fill(0);
            self.seen_words = 0;
            self.buffer_data_packets = (fec_info & 0xFFC0_0000) >> 22;
            if self.early {
                let data = self.buffer_data_packets as usize;
                self.pending_slot.clear();
                self.pending_slot.resize(data, u16::MAX);
            }
            self.fec_percentage = (fec_info & 0xFF0) >> 4;
            self.buffer_parity_packets =
                (self.buffer_data_packets * self.fec_percentage).div_ceil(100);
            self.buffer_first_parity_seq = self
                .buffer_lowest_seq
                .wrapping_add(self.buffer_data_packets as u16);
            self.buffer_highest_seq = self
                .buffer_first_parity_seq
                .wrapping_add(self.buffer_parity_packets as u16)
                .wrapping_sub(1);
            self.current_block = block;
            self.last_block = (blocks >> 6) & 0x3;

            io.stats.packet_count_video = io
                .stats
                .packet_count_video
                .wrapping_add(self.buffer_data_packets);
            io.stats.packet_count_fec = io
                .stats
                .packet_count_fec
                .wrapping_add(self.buffer_parity_packets);
        }

        if is_before16(self.buffer_highest_seq.into(), packet.seq.into()) {
            return Err(packet);
        }

        let seq = packet.seq;
        let rtp = packet.rtp_timestamp;
        let arrived_us = packet.receive_time_us;
        let is_parity = !is_before16(seq.into(), self.buffer_first_parity_seq.into());
        self.queue_packet(packet, is_parity)?;
        if self.pending.len() == 1 {
            io.sink.incoming_frame(frame, rtp);
        }

        if self.use_fast_queue_path {
            self.received_highest_seq = seq;
        } else if self.pending.len() == 1 {
            self.missing_packets += u32::from(seq.wrapping_sub(self.buffer_lowest_seq));
            self.received_highest_seq = seq;
        } else if is_before16(self.received_highest_seq.into(), seq.into()) {
            self.missing_packets +=
                u32::from(seq.wrapping_sub(self.received_highest_seq).wrapping_sub(1));
            self.received_highest_seq = seq;
        } else {
            // An accepted packet behind the highest one fills a hole.
            self.missing_packets = self.missing_packets.wrapping_sub(1);
        }

        if is_parity {
            self.received_parity_packets += 1;
        } else {
            self.received_data_packets += 1;
        }

        if self.early && !is_parity {
            self.forward_ready(seq, depacketizer, io);
        }

        // An incomplete contiguous prefix cannot need repair or start a gap timer.
        if self.use_fast_queue_path && self.pending.len() < self.buffer_data_packets as usize {
            self.gap_since_us = None;
            return Ok(());
        }
        if self.reconstruct_frame(io) == 0 {
            self.gap_since_us = None;
            self.tail_since_us = None;
            if self.rfi_retry_us.is_some() && self.wrong_prediction_us.is_none() {
                // The prediction was wrong; stop predicting for a while.
                self.wrong_prediction_us = Some(io.now_us);
            }
            self.finish_fec_block(io, false);
            self.stage_complete_fec_block(depacketizer, io);
            if self.current_block < self.last_block {
                self.current_block += 1;
                self.queue_completed_ahead(depacketizer, io);
            } else {
                self.submit_completed_frame(depacketizer, io);
                self.current_frame = self.current_frame.wrapping_add(1);
                self.current_block = 0;
                self.rfi_retry_us = None;
                if self.records {
                    depacketizer.finish_pyrowave_frame(io);
                }
            }
        } else if self.records
            && self.current_block == self.last_block
            && self.received_highest_seq == self.buffer_highest_seq
        {
            self.tail_since_us.get_or_insert(arrived_us);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod wrap_tests {
    use super::*;
    use crate::video::{COLORSPACE_REC_709, VIDEO_FORMAT_MASK_H264};

    fn test_config() -> VideoConfig {
        VideoConfig {
            format: VIDEO_FORMAT_MASK_H264,
            packet_size: 1392,
            app_version: [7, 1, 431, -1],
            rfi: false,
            pyrowave_records: false,
            colorspace: COLORSPACE_REC_709,
            encryption_key: None,
            early_chunks: false,
            capture_timing: false,
        }
    }

    fn pkt(seq: u16, timestamp: u32) -> Packet {
        Packet {
            buf: vec![0u8; 64].into_boxed_slice(),
            len: 32,
            seq,
            rtp_timestamp: timestamp,
            receive_time_us: 0,
            presentation_time_us: 0,
            is_parity: false,
        }
    }

    #[test]
    fn unwrapper_crosses_multiple_32bit_wraps_monotonically_and_handles_oos() {
        // Zero timestamps (legacy Sunshine without RTP PTS) remain 0 so synthetic fallback stays intact.
        let mut zero_stream = RtpTimestampUnwrapper::default();
        assert_eq!(zero_stream.unwrap_us(0), 0);
        assert_eq!(zero_stream.unwrap_us(0), 0);

        let mut unwrap = RtpTimestampUnwrapper::default();
        let pre_wrap = 0xFFFF_F000u32;
        let pts_pre = unwrap.unwrap_us(pre_wrap);
        assert_eq!(pts_pre, (u64::from(pre_wrap) * 1000) / 90);

        // Wrapping right through 0 (13.25h) advances cleanly beyond pre_wrap.
        let pts_at_zero = unwrap.unwrap_us(0);
        assert_eq!(pts_at_zero, ((u128::from(1u64 << 32) * 1000) / 90) as u64);
        assert!(pts_at_zero > pts_pre);

        // An OOS packet from just before the wrap resolves below pts_at_zero without rewinding epoch.
        let pts_oos = unwrap.unwrap_us(0xFFFF_FC00);
        assert!(pts_oos > pts_pre && pts_oos < pts_at_zero);

        // Further post-wrap progression through epoch 1 and a second 2^32 rollover stay strictly monotonic.
        // Long multi-hour jumps confirm cleanly across two consecutive frames without corrupting epochs
        // on isolated spike timestamps.
        let mut pts_epoch1 = unwrap.unwrap_us(90_000);
        assert!(pts_epoch1 > pts_at_zero);
        let corrupt_spike = unwrap.unwrap_us(0x9000_0000);
        let post_spike = unwrap.unwrap_us(91_500);
        assert!(post_spike > pts_epoch1 && post_spike < corrupt_spike);
        pts_epoch1 = post_spike;

        for rtp in [
            0x4000_0000u32,
            0x4000_05DC,
            0x8000_0000,
            0x8000_05DC,
            0xC000_0000,
            0xC000_05DC,
            0xFFFF_E000,
            0xFFFF_E5DC,
        ] {
            let next = unwrap.unwrap_us(rtp);
            assert!(next >= pts_epoch1);
            pts_epoch1 = next;
        }
        let pts_after_wrap2 = unwrap.unwrap_us(3_000);
        assert!(pts_after_wrap2 > pts_epoch1);
        assert!(
            pts_after_wrap2 > ((u128::from(1u64 << 33) * 1000) / 90) as u64,
            "second rollover must enter epoch 2"
        );
    }

    #[test]
    fn prediction_cooldown_clears_across_rtp_wrap() {
        let mut queue = RtpQueue::new(&test_config());

        let pkt_at = |seq, timestamp, receive_time_us| Packet {
            receive_time_us,
            ..pkt(seq, timestamp)
        };

        // A frame just before the wrap completes although it was predicted lost.
        let mut at = 1_000_000;
        assert!(
            queue
                .queue_packet(pkt_at(10, 0xFFFF_FC00, at), false)
                .is_ok()
        );
        let pts_us = queue.pending[0].presentation_time_us;
        let wrong_us = at;
        queue.wrong_prediction_us = Some(wrong_us);

        // The next one wraps past 0: still inside the cooldown, PTS advances monotonically.
        queue.pending.clear();
        at += 28_000;
        assert!(queue.queue_packet(pkt_at(13, 1_500, at), false).is_ok());
        assert!(queue.block_presentation_us > pts_us);
        assert_eq!(
            queue.wrong_prediction_us,
            Some(wrong_us),
            "must stay latched until SPECULATIVE_RFI_COOLDOWN_PERIOD_US elapses"
        );

        // Advance smoothly past the 300 s cooldown (> 27_000_000 ticks past the wrap).
        let mut ts = 1_500u32;
        for step in 0..10u16 {
            queue.pending.clear();
            ts = ts.wrapping_add(31 * 90_000);
            at += 31_000_000;
            assert!(queue.queue_packet(pkt_at(14 + step, ts, at), false).is_ok());
        }
        assert_eq!(
            queue.wrong_prediction_us, None,
            "the cooldown must clear across 2^32 RTP wrap instead of latching for 13.25h"
        );
    }
}
