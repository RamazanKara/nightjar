//! The RTP audio queue: reorders 4-packet FEC blocks, recovers up to two lost packets per
//! block from its parity packets, and releases packets in sequence, with gaps once a block is
//! given up. Port of `RtpAudioQueue.c` with Nightjar's patch (the out-of-sequence wait is in
//! microseconds).
//! Modified 2026-12-24 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to share the negotiated packet duration with the startup check.
//! Modified 2026-12-29 by [Rubylight](https://github.com/RamazanKara/Rubylight) to drain borrowed packets.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) for timed audio recovery
//! and for sequence numbers that cannot belong to the stream.

use std::collections::VecDeque;

use super::AudioStats;
use crate::fec::{AUDIO_PARITY_MATRIX, ReedSolomon};

/// How long to wait for out-of-sequence shards after a block should have arrived.
const RTPQ_OOS_WAIT_TIME_MS: u64 = 10;
/// Only very recent reordering earns extra time for the next missing packet.
const REORDER_MEMORY_US: u64 = 5_000_000;
const DATA_SHARDS: usize = 4;
const FEC_SHARDS: usize = 2;
const TOTAL_SHARDS: usize = DATA_SHARDS + FEC_SHARDS;
const CACHED_FEC_BLOCK_LIMIT: usize = 4;
const RTP_HEADER: usize = 12;
const FEC_HEADER: usize = 12;

pub(super) const RTP_PAYLOAD_TYPE_AUDIO: u8 = 97;
const RTP_PAYLOAD_TYPE_FEC: u8 = 127;

/// What the receiver should do after [`AudioQueue::add_packet`].
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AddResult {
    /// Dropped, duplicated or waiting for earlier packets.
    Queued,
    /// The packet is the next in sequence: play it now.
    HandleNow,
    /// Play the packet now, then drain the contiguous packets already buffered behind it.
    HandleNowAndDrain,
    /// Packets are ready in [`AudioQueue::drain_ready`].
    Ready,
}

/// A packet released by the queue.
pub(super) enum Queued<'a> {
    /// The next packet, with this sequence number (unencrypted, CBC, or FEC-recovered AEAD).
    Packet { seq: u16, bytes: &'a [u8] },
    /// The next packet's plaintext, already authenticated on arrival before queueing.
    Plain(&'a [u8]),
    /// The next packet was lost and could not be recovered.
    Lost,
}

/// The RTP header fields the queue uses, in host order.
pub(super) struct RtpHeader {
    pub packet_type: u8,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

impl RtpHeader {
    pub(super) fn parse(packet: &[u8]) -> Self {
        Self {
            packet_type: packet[1],
            seq: u16::from_be_bytes([packet[2], packet[3]]),
            timestamp: u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
            ssrc: u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]),
        }
    }
}

struct FecBlock {
    /// Four data packets (header and payload) then two parity shards, kept in a `Vec` so
    /// cached blocks resize in place when audio packet sizes change.
    storage: Vec<u8>,
    /// Pre-decrypted AEAD payloads for out-of-order data packets authenticated on arrival while
    /// `storage` keeps the wire ciphertext+tag for RS-FEC recovery of missing siblings.
    plain: [Vec<u8>; DATA_SHARDS],
    has_plain: [bool; DATA_SHARDS],
    marks: [bool; TOTAL_SHARDS],
    payload_type: u8,
    base_seq: u16,
    base_timestamp: u32,
    ssrc: u32,
    queue_time_us: u64,
    data_received: u8,
    fec_received: u8,
    fully_reassembled: bool,
    next_data_index: u8,
    allow_discontinuity: bool,
    block_size: u16,
}

impl FecBlock {
    fn data_packet_size(&self) -> usize {
        RTP_HEADER + self.block_size as usize
    }

    fn data_packet(&self, index: usize) -> &[u8] {
        let size = self.data_packet_size();
        &self.storage[index * size..(index + 1) * size]
    }

    fn data_packet_mut(&mut self, index: usize) -> &mut [u8] {
        let size = self.data_packet_size();
        &mut self.storage[index * size..(index + 1) * size]
    }

    fn fec_shard_mut(&mut self, index: usize) -> &mut [u8] {
        let start = DATA_SHARDS * self.data_packet_size() + index * self.block_size as usize;
        &mut self.storage[start..start + self.block_size as usize]
    }

    /// The six RS shards: data payloads after their RTP headers, then the parity shards.
    fn shards(&mut self) -> [&mut [u8]; TOTAL_SHARDS] {
        let size = self.data_packet_size();
        let block = self.block_size as usize;
        let (data, fec) = self.storage.split_at_mut(DATA_SHARDS * size);
        let (d0, data) = data.split_at_mut(size);
        let (d1, data) = data.split_at_mut(size);
        let (d2, d3) = data.split_at_mut(size);
        let (f0, f1) = fec.split_at_mut(block);
        [
            &mut d0[RTP_HEADER..],
            &mut d1[RTP_HEADER..],
            &mut d2[RTP_HEADER..],
            &mut d3[RTP_HEADER..],
            f0,
            &mut f1[..block],
        ]
    }
}

fn is_before16(x: u16, y: u16) -> bool {
    x.wrapping_sub(y) > 0x7FFF
}

/// This many data packets in a row from before the queue, with none from it for
/// [`RESTART_AFTER_US`], are not late ones: the numbers ran past half their range in an outage.
const RESTART_LATE_PACKETS: u32 = 16;
const RESTART_AFTER_US: u64 = 500_000;
/// So many data packets one after the other far ahead of the queue are the stream after a gap
/// the clock did not see. Fewer are damaged ones.
const AHEAD_PACKETS: u32 = 4;
/// The most packets an AC3 or E-AC3 frame goes out in (7.1 E-AC3 at 1,024 kbps).
const FRAME_CHUNKS: u64 = 4;
pub(super) const INCOMPATIBLE_STREAK: u32 = 8;
pub(super) const MAX_FEC_BLOCKS: usize = 64;
/// Under AEAD, cap unauthenticated FEC-only blocks so spoofed parity cannot fill the queue.
pub(super) const MAX_AEAD_FEC_ONLY_BLOCKS: usize = 4;
/// Under AEAD, reject unauthenticated FEC packets beyond one queue window ahead of `oldest`
/// so spoofed far-future parity cannot pin `MAX_AEAD_FEC_ONLY_BLOCKS` for minutes.
pub(super) const MAX_AEAD_FEC_LOOKAHEAD_SEQS: u16 = (MAX_FEC_BLOCKS * DATA_SHARDS) as u16;

pub(super) struct AudioQueue {
    /// Blocks in sequence order.
    // Move only pointers when recycling blocks or inserting late packets.
    blocks: VecDeque<Box<FecBlock>>,
    #[expect(clippy::vec_box, reason = "reuse the queue's boxed blocks")]
    free_blocks: Vec<Box<FecBlock>>,
    rs: ReedSolomon,
    next_rtp_seq: u16,
    oldest_rtp_base_seq: Option<u16>,
    /// Original data actually received in the last two blocks. A repeat is not reordering.
    recent_data: [Option<u16>; 2 * DATA_SHARDS],
    reorder_until_us: u64,
    /// Data packets from before the queue since the last one that was not, and when that came.
    late_streak: u32,
    last_current_us: u64,
    /// The newest data packet of those too far ahead to belong here, and how many came one after the other.
    ahead_run: (u16, u32),
    synchronizing: bool,
    incompatible_server: bool,
    incompatible_streak: u32,
    authenticated_aead: bool,
    pub(super) packet_duration_us: u64,
    /// RTP timestamp increment per audio packet (`packet_duration_ms` for Opus/PCM16/Dolby,
    /// or `frames_per_packet` for Hi-Res PCM). Separated from `packet_duration_us` so RS-FEC
    /// recovery reconstructs the exact wire RTP timestamp needed for AEAD AAD verification
    /// while wall-clock jitter timeouts use true packet microseconds.
    timestamp_step: u32,
    /// AC3 and E-AC3 streams: a frame's chunks go out together, not one per packet duration.
    chunked: bool,
    pub(super) stats: AudioStats,
}

impl AudioQueue {
    pub(super) fn new(packet_duration_ms: u32) -> Self {
        Self {
            blocks: VecDeque::new(),
            free_blocks: Vec::new(),
            rs: ReedSolomon::with_parity_matrix(DATA_SHARDS, FEC_SHARDS, &AUDIO_PARITY_MATRIX)
                .expect("4+2 code"),
            next_rtp_seq: 0,
            oldest_rtp_base_seq: None,
            recent_data: [None; 2 * DATA_SHARDS],
            reorder_until_us: 0,
            late_streak: 0,
            last_current_us: 0,
            ahead_run: (0, 0),
            synchronizing: true,
            incompatible_server: false,
            incompatible_streak: 0,
            authenticated_aead: false,
            packet_duration_us: u64::from(packet_duration_ms) * 1000,
            timestamp_step: packet_duration_ms,
            chunked: false,
            stats: AudioStats::default(),
        }
    }

    /// Sets the true packet duration in microseconds when it differs from `packet_duration_ms`
    /// (e.g. Hi-Res PCM packets shorter than 5 ms or at 44.1/88.2/176.4 kHz).
    pub(super) fn set_packet_duration_us(&mut self, duration_us: u32) {
        self.packet_duration_us = u64::from(duration_us.max(1));
    }

    /// Sets the RTP timestamp step per packet when it differs from `packet_duration_ms`
    /// (e.g. Hi-Res PCM stepping by `frames_per_packet`).
    pub(super) fn set_timestamp_step(&mut self, step: u32) {
        self.timestamp_step = step.max(1);
    }

    /// The stream uses authenticated AEAD on audio data packets, so unauthenticated FEC parity
    /// packets must neither initialize queue synchronization nor latch `incompatible_server`.
    pub(super) fn set_authenticated_aead(&mut self, enabled: bool) {
        self.authenticated_aead = enabled;
        if enabled {
            self.incompatible_server = false;
            self.incompatible_streak = 0;
        }
    }

    /// The stream sends each 32 ms frame as a burst of chunks, so a block's packets arrive over
    /// less time than four packet durations, often in one burst.
    pub(super) fn frames_in_chunks(&mut self) {
        self.chunked = true;
    }

    #[cfg(test)]
    pub(super) fn blocks_len(&self) -> usize {
        self.blocks.len()
    }

    fn allocate_block(&mut self, block_size: u16) -> Box<FecBlock> {
        let size =
            DATA_SHARDS * (RTP_HEADER + block_size as usize) + FEC_SHARDS * block_size as usize;
        if let Some(mut block) = self.free_blocks.pop() {
            block.storage.resize(size, 0);
            block.has_plain = [false; DATA_SHARDS];
            block.block_size = block_size;
            return block;
        }
        Box::new(FecBlock {
            storage: vec![0; size],
            plain: std::array::from_fn(|_| Vec::new()),
            has_plain: [false; DATA_SHARDS],
            marks: [true; TOTAL_SHARDS],
            payload_type: 0,
            base_seq: 0,
            base_timestamp: 0,
            ssrc: 0,
            queue_time_us: 0,
            data_received: 0,
            fec_received: 0,
            fully_reassembled: false,
            next_data_index: 0,
            allow_discontinuity: false,
            block_size,
        })
    }

    fn free_block_head(&mut self) {
        let head = self.blocks.pop_front().expect("the head exists");
        self.oldest_rtp_base_seq = Some(head.base_seq.wrapping_add(DATA_SHARDS as u16));
        // Completing a block, recovered or not, means we are synchronized with the host.
        self.synchronizing = false;
        if self.free_blocks.len() < CACHED_FEC_BLOCK_LIMIT {
            self.free_blocks.push(head);
        }
    }

    /// Counts data packets from before the queue. After an outage of more than 32,767 packets
    /// every new one looks like that, and the sound would stay off until the numbers came round
    /// again, so the queue then starts over at the next packet.
    fn restart_after_outage(&mut self, seq: u16, now_us: u64) {
        let Some(oldest) = self.oldest_rtp_base_seq else {
            return;
        };
        if !is_before16(seq, oldest) {
            self.late_streak = 0;
            self.last_current_us = now_us;
            return;
        }
        self.late_streak += 1;
        if self.late_streak < RESTART_LATE_PACKETS
            || now_us.saturating_sub(self.last_current_us) < RESTART_AFTER_US
        {
            return;
        }
        while let Some(block) = self.blocks.pop_front() {
            if self.free_blocks.len() < CACHED_FEC_BLOCK_LIMIT {
                self.free_blocks.push(block);
            }
        }
        self.oldest_rtp_base_seq = None;
        self.recent_data.fill(None);
        self.reorder_until_us = 0;
        self.synchronizing = true;
    }

    /// Whether the plain packet `seq` is farther ahead than the host can have sent: more than a
    /// queue window, and more than twice the packets of the time since the last current one.
    fn too_far_ahead(&self, seq: u16, now_us: u64) -> bool {
        let Some(oldest) = self
            .oldest_rtp_base_seq
            .filter(|_| !self.authenticated_aead)
        else {
            return false;
        };
        let ahead = seq.wrapping_sub(oldest);
        if ahead <= MAX_AEAD_FEC_LOOKAHEAD_SEQS || ahead > 0x7FFF {
            return false;
        }
        let elapsed = now_us.saturating_sub(self.last_current_us);
        let per_duration = 2 * if self.chunked { FRAME_CHUNKS } else { 1 };
        u64::from(ahead - MAX_AEAD_FEC_LOOKAHEAD_SEQS)
            > per_duration * elapsed / self.packet_duration_us.max(1)
    }

    /// Whether data packet `seq` is left out as [`Self::too_far_ahead`].
    fn skips_data(&mut self, seq: u16, now_us: u64) -> bool {
        if !self.too_far_ahead(seq, now_us) {
            self.ahead_run.1 = 0;
            return false;
        }
        let (newest, count) = self.ahead_run;
        let near = DATA_SHARDS as u16;
        if count == 0 || (seq.wrapping_sub(newest) > near && newest.wrapping_sub(seq) > near) {
            self.ahead_run = (seq, 1);
        } else if (1..=near).contains(&seq.wrapping_sub(newest)) {
            self.ahead_run = (seq, count + 1);
        }
        // One sent again or a little late belongs to the run, but proves nothing new.
        self.ahead_run.1 < AHEAD_PACKETS
    }

    /// Finds or creates the block a packet belongs to; `None` rejects the packet.
    fn block_for_packet(
        &mut self,
        header: &RtpHeader,
        packet: &[u8],
        now_us: u64,
    ) -> Option<usize> {
        let length = packet.len();
        let (payload_type, base_seq, base_timestamp, ssrc, block_size);
        if header.packet_type == RTP_PAYLOAD_TYPE_AUDIO {
            self.stats.packet_count_audio += 1;
            if self.skips_data(header.seq, now_us) {
                return None;
            }
            self.restart_after_outage(header.seq, now_us);

            // Redundancy sends the previous data packet again, even across a block
            // boundary. A late original, including a missing last shard, still counts.
            let slot = usize::from(header.seq) % self.recent_data.len();
            if !self.synchronizing
                && self
                    .oldest_rtp_base_seq
                    .is_some_and(|oldest| is_before16(header.seq, oldest))
                && self.recent_data[slot] != Some(header.seq)
            {
                self.stats.packet_count_oos += 1;
                self.reorder_until_us = now_us.saturating_add(REORDER_MEMORY_US);
            }

            payload_type = header.packet_type;
            base_seq = (header.seq / DATA_SHARDS as u16) * DATA_SHARDS as u16;
            base_timestamp = header
                .timestamp
                .wrapping_sub(u32::from(header.seq - base_seq).wrapping_mul(self.timestamp_step));
            ssrc = header.ssrc;
            block_size = (length - RTP_HEADER) as u16;
        } else if header.packet_type == RTP_PAYLOAD_TYPE_FEC {
            // A zero-byte parity shard cannot repair anything (moonlight-common-c 412c37d).
            if length <= RTP_HEADER + FEC_HEADER {
                self.stats.packet_count_fec_invalid += 1;
                return None;
            }
            self.stats.packet_count_fec += 1;

            let fec = &packet[RTP_HEADER..];
            payload_type = fec[1];
            base_seq = u16::from_be_bytes([fec[2], fec[3]]);
            base_timestamp = u32::from_be_bytes([fec[4], fec[5], fec[6], fec[7]]);
            ssrc = u32::from_be_bytes([fec[8], fec[9], fec[10], fec[11]]);

            if fec[0] as usize >= FEC_SHARDS || payload_type != RTP_PAYLOAD_TYPE_AUDIO {
                self.stats.packet_count_fec_invalid += 1;
                return None;
            }
            if base_seq % DATA_SHARDS as u16 != 0 {
                // Blocks must start on a 4-packet boundary (not so on GFE 3.13). Require a
                // consecutive streak before latching so a stray malformed packet cannot shut FEC off.
                // AEAD hosts never run legacy GFE 3.13, so unauthenticated FEC cannot disable FEC.
                self.stats.packet_count_fec_invalid += 1;
                if !self.authenticated_aead {
                    self.incompatible_streak = self.incompatible_streak.saturating_add(1);
                    if self.incompatible_streak >= INCOMPATIBLE_STREAK {
                        self.incompatible_server = true;
                    }
                }
                return None;
            }
            if self.too_far_ahead(base_seq, now_us) {
                self.stats.packet_count_fec_invalid += 1;
                return None;
            }
            if self.authenticated_aead && self.oldest_rtp_base_seq.is_none() {
                // Wait for an authenticated data packet before establishing queue sync.
                return None;
            }
            block_size = (length - RTP_HEADER - FEC_HEADER) as u16;
        } else {
            return None;
        }

        // Start at the next block boundary, so a stream joined mid-block reports no loss.
        let oldest = match self.oldest_rtp_base_seq {
            None => {
                let start = base_seq.wrapping_add(DATA_SHARDS as u16);
                self.oldest_rtp_base_seq = Some(start);
                self.next_rtp_seq = start;
                self.late_streak = 0;
                self.last_current_us = now_us;
                self.incompatible_streak = 0;
                return None;
            }
            Some(oldest) => oldest,
        };

        if is_before16(base_seq, oldest) {
            return None;
        }

        let mut position = self.blocks.len();
        for (index, block) in self.blocks.iter_mut().enumerate() {
            if block.base_seq == base_seq {
                if self.authenticated_aead
                    && header.packet_type == RTP_PAYLOAD_TYPE_AUDIO
                    && block.data_received == 0
                    && block.next_data_index == 0
                {
                    if block.block_size != block_size
                        || block.ssrc != ssrc
                        || (!self.chunked && block.base_timestamp != base_timestamp)
                    {
                        // An unauthenticated FEC packet pre-allocated this slot with
                        // mismatched metadata; overwrite it with the authenticated audio
                        // packet's metadata and discard its unauthenticated FEC shards.
                        self.stats.packet_count_fec_invalid += 1;
                        let size = DATA_SHARDS * (RTP_HEADER + block_size as usize)
                            + FEC_SHARDS * block_size as usize;
                        block.storage.clear();
                        block.storage.resize(size, 0);
                        block.has_plain = [false; DATA_SHARDS];
                        block.marks = [true; TOTAL_SHARDS];
                        block.payload_type = payload_type;
                        block.base_timestamp = base_timestamp;
                        block.ssrc = ssrc;
                        block.queue_time_us = now_us;
                        block.data_received = 0;
                        block.fec_received = 0;
                        block.fully_reassembled = false;
                        block.next_data_index = 0;
                        block.allow_discontinuity = false;
                        block.block_size = block_size;
                        self.incompatible_streak = 0;
                        return Some(index);
                    }
                    // Anchor wait timeouts to the first authenticated data packet rather
                    // than an earlier unauthenticated FEC packet.
                    block.queue_time_us = now_us;
                }
                if block.block_size != block_size {
                    // Hosts with variable packet sizes cannot use this FEC scheme.
                    self.stats.packet_count_fec_invalid += 1;
                    if !self.authenticated_aead {
                        self.incompatible_streak = self.incompatible_streak.saturating_add(1);
                        if self.incompatible_streak >= INCOMPATIBLE_STREAK {
                            self.incompatible_server = true;
                        }
                    }
                    return None;
                }
                if self.authenticated_aead
                    && (block.ssrc != ssrc
                        || (header.packet_type == RTP_PAYLOAD_TYPE_FEC
                            && !self.chunked
                            && block.base_timestamp != base_timestamp))
                {
                    self.stats.packet_count_fec_invalid += 1;
                    return None;
                }
                self.incompatible_streak = 0;
                return if block.fully_reassembled {
                    None
                } else {
                    Some(index)
                };
            } else if is_before16(base_seq, block.base_seq) {
                position = index;
                break;
            }
        }

        self.incompatible_streak = 0;
        if self.authenticated_aead && header.packet_type == RTP_PAYLOAD_TYPE_FEC {
            if base_seq.wrapping_sub(oldest) > MAX_AEAD_FEC_LOOKAHEAD_SEQS {
                self.stats.packet_count_fec_invalid += 1;
                return None;
            }
            if self.blocks.iter().filter(|b| b.data_received == 0).count()
                >= MAX_AEAD_FEC_ONLY_BLOCKS
            {
                return None;
            }
        }
        if self.blocks.len() >= MAX_FEC_BLOCKS {
            return None;
        }

        let mut block = self.allocate_block(block_size);
        block.marks = [true; TOTAL_SHARDS];
        block.payload_type = payload_type;
        block.base_seq = base_seq;
        block.base_timestamp = base_timestamp;
        block.ssrc = ssrc;
        block.queue_time_us = now_us;
        block.data_received = 0;
        block.fec_received = 0;
        block.fully_reassembled = false;
        block.next_data_index = 0;
        block.allow_discontinuity = false;
        self.blocks.insert(position, block);
        Some(position)
    }

    fn complete_fec_block(&mut self, index: usize) -> bool {
        let block = &mut self.blocks[index];
        if usize::from(block.data_received + block.fec_received) < DATA_SHARDS {
            return false;
        }
        if usize::from(block.data_received) == DATA_SHARDS {
            return true;
        }
        let marks = block.marks;
        let len = block.block_size as usize;
        {
            let mut shards = block.shards();
            if self.rs.decode(&mut shards, &marks, len).is_err() {
                return false;
            }
        }
        let step = self.timestamp_step;
        for i in 0..DATA_SHARDS {
            if block.marks[i] {
                let (payload_type, seq, ts, ssrc) = (
                    block.payload_type,
                    block.base_seq.wrapping_add(i as u16),
                    block
                        .base_timestamp
                        .wrapping_add((i as u32).wrapping_mul(step)),
                    block.ssrc,
                );
                let packet = block.data_packet_mut(i);
                packet[0] = 0x80;
                packet[1] = payload_type;
                packet[2..4].copy_from_slice(&seq.to_be_bytes());
                packet[4..8].copy_from_slice(&ts.to_be_bytes());
                packet[8..12].copy_from_slice(&ssrc.to_be_bytes());
                block.marks[i] = false;
            }
        }
        let recovered = DATA_SHARDS as u32 - u32::from(block.data_received);
        self.stats.packet_count_fec_recovered += recovered;
        true
    }

    fn has_packet_ready(&self) -> bool {
        self.blocks.front().is_some_and(|head| {
            let index = head.next_data_index as usize;
            (!head.marks[index] && head.base_seq.wrapping_add(index as u16) == self.next_rtp_seq)
                || head.allow_discontinuity
        })
    }

    fn handle_missing_packets(&mut self, now_us: u64) {
        let Some(head) = self.blocks.front() else {
            return;
        };
        if self.authenticated_aead {
            // Under AEAD, unauthenticated FEC-only blocks must never advance
            // `next_rtp_seq` / `oldest_rtp_base_seq` or abandon an in-flight block.
            let Some(first_auth) = self.blocks.iter().position(|b| b.data_received > 0) else {
                return;
            };
            if is_before16(self.next_rtp_seq, head.base_seq) {
                for _ in 0..first_auth {
                    let dropped = self.blocks.pop_front().expect("leading FEC-only block");
                    if self.free_blocks.len() < CACHED_FEC_BLOCK_LIMIT {
                        self.free_blocks.push(dropped);
                    }
                }
                let auth_head = self.blocks.front().expect("authenticated head exists");
                self.next_rtp_seq = auth_head.base_seq;
                self.oldest_rtp_base_seq = Some(auth_head.base_seq);
                if self.has_packet_ready() {
                    return;
                }
            }
        } else if is_before16(self.next_rtp_seq, head.base_seq) {
            // A whole block before the oldest one we have was lost: resynchronize on it.
            self.next_rtp_seq = head.base_seq;
            self.oldest_rtp_base_seq = Some(head.base_seq);
            return;
        }
        if self.deadline_us().is_some_and(|due| now_us >= due) {
            self.stats.packet_count_fec_failed += 1;
            self.blocks[0].allow_discontinuity = true;
        }
    }

    /// Wait for evidence that the sender has moved on. Parity alone is not that
    /// evidence on an authenticated stream. Never give a full block's worth of
    /// extra time to a short burst (in particular, a 32 ms Dolby frame).
    pub(super) fn deadline_us(&self) -> Option<u64> {
        let head = self.blocks.front()?;
        let next = self
            .blocks
            .iter()
            .skip(1)
            .find(|b| !self.authenticated_aead || b.data_received > 0)?;
        let normal_end = head
            .queue_time_us
            .saturating_add(self.packet_duration_us * DATA_SHARDS as u64);
        // Preserve the full repair interval for genuinely reordered Opus.
        // For Dolby, four 32 ms frames are far longer than a single burst.
        let end = if self.chunked || self.packet_duration_us >= 32_000 {
            normal_end.min(next.queue_time_us)
        } else {
            normal_end
        };
        Some(
            end.saturating_add(RTPQ_OOS_WAIT_TIME_MS * 1000)
                .min(self.reorder_until_us),
        )
    }

    pub(super) fn expire(&mut self, now_us: u64) {
        if self.deadline_us().is_some_and(|due| now_us >= due) {
            self.handle_missing_packets(now_us);
        }
    }

    /// `RtpaAddPacket`: `packet` is the whole datagram (at most `MAX_PACKET_SIZE` bytes, or
    /// `MAX_UNCHUNKED_PACKET_SIZE` for unchunked AC3 and E-AC3; blocks size to their packets).
    /// When `plain` is `Some`, the data packet was already AEAD-authenticated and decrypted
    /// before queueing; if buffered out of order, `plain` is cached alongside the wire ciphertext
    /// so RS-FEC operates on encrypted shards without re-running AEAD replay checks on drain.
    pub(super) fn add_packet(
        &mut self,
        header: &RtpHeader,
        packet: &[u8],
        plain: Option<&[u8]>,
        now_us: u64,
    ) -> AddResult {
        if self.incompatible_server {
            return if header.packet_type == RTP_PAYLOAD_TYPE_AUDIO {
                AddResult::HandleNow
            } else {
                AddResult::Queued
            };
        }

        let Some(index) = self.block_for_packet(header, packet, now_us) else {
            if self.blocks.len() >= MAX_FEC_BLOCKS
                && !self.has_packet_ready()
                && (!self.authenticated_aead || header.packet_type == RTP_PAYLOAD_TYPE_AUDIO)
            {
                self.handle_missing_packets(now_us);
                let max_wait_us =
                    self.packet_duration_us * DATA_SHARDS as u64 + RTPQ_OOS_WAIT_TIME_MS * 1000;
                if self.blocks.len() >= MAX_FEC_BLOCKS
                    && !self.has_packet_ready()
                    && (self.authenticated_aead
                        || now_us.wrapping_sub(self.blocks[0].queue_time_us) > max_wait_us)
                {
                    self.stats.packet_count_fec_failed += 1;
                    self.blocks[0].allow_discontinuity = true;
                }
            }
            return if self.has_packet_ready() {
                AddResult::Ready
            } else {
                AddResult::Queued
            };
        };

        if header.packet_type == RTP_PAYLOAD_TYPE_AUDIO {
            let block = &mut self.blocks[index];
            let pos = header.seq.wrapping_sub(block.base_seq) as usize;
            if !block.marks[pos] {
                return AddResult::Queued;
            }
            self.recent_data[usize::from(header.seq) % (2 * DATA_SHARDS)] = Some(header.seq);
            let next_seq = header.seq.wrapping_add(1);
            let in_order = header.seq == self.next_rtp_seq;
            let finishes_block =
                in_order && next_seq == block.base_seq.wrapping_add(DATA_SHARDS as u16);
            // The last arriving data shard needs no FEC copy if it plays directly,
            // even when earlier arrivals are still waiting behind it.
            if !in_order || (!finishes_block && usize::from(block.data_received) + 1 < DATA_SHARDS)
            {
                block.data_packet_mut(pos).copy_from_slice(packet);
                if !in_order && let Some(plain_bytes) = plain {
                    block.plain[pos].clear();
                    block.plain[pos].extend_from_slice(plain_bytes);
                    block.has_plain[pos] = true;
                }
            }
            block.marks[pos] = false;
            block.data_received += 1;

            // The common case: the next packet in order is played right away.
            if in_order {
                if usize::from(block.data_received) == DATA_SHARDS {
                    block.fully_reassembled = true;
                }
                self.next_rtp_seq = next_seq;
                block.next_data_index += 1;
                if finishes_block {
                    self.free_block_head();
                } else if block.fec_received != 0 && self.complete_fec_block(index) {
                    // A late data packet (including a repeat) can be the fourth shard.
                    // Drain its repaired siblings in this same call.
                    self.blocks[index].fully_reassembled = true;
                }
                return if self.has_packet_ready() {
                    AddResult::HandleNowAndDrain
                } else {
                    AddResult::HandleNow
                };
            }
        } else {
            let shard = packet[RTP_HEADER] as usize;
            let block = &mut self.blocks[index];
            if !block.marks[DATA_SHARDS + shard] {
                return AddResult::Queued;
            }
            block
                .fec_shard_mut(shard)
                .copy_from_slice(&packet[RTP_HEADER + FEC_HEADER..]);
            block.marks[DATA_SHARDS + shard] = false;
            block.fec_received += 1;
        }

        if self.complete_fec_block(index) {
            self.blocks[index].fully_reassembled = true;
        }

        if !self.has_packet_ready() {
            self.handle_missing_packets(now_us);
        }

        if self.has_packet_ready() {
            AddResult::Ready
        } else {
            AddResult::Queued
        }
    }

    /// Lend queued bytes to the renderer before recycling their block.
    pub(super) fn drain_ready(&mut self, mut play: impl FnMut(Queued<'_>, &mut AudioStats)) {
        while self.has_packet_ready() {
            let head = &mut self.blocks[0];
            let index = head.next_data_index as usize;
            let seq = head.base_seq.wrapping_add(index as u16);

            let queued = if head.marks[index] {
                // Only a discontinuity can make a missing shard ready.
                Queued::Lost
            } else if head.has_plain[index] {
                Queued::Plain(&head.plain[index])
            } else {
                Queued::Packet {
                    seq,
                    bytes: head.data_packet(index),
                }
            };
            play(queued, &mut self.stats);
            head.next_data_index += 1;
            self.next_rtp_seq = self.next_rtp_seq.wrapping_add(1);
            if usize::from(head.next_data_index) == DATA_SHARDS {
                self.free_block_head();
            }
        }
    }
}
