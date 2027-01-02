//! Audio receive: RTP reordering with 4+2 Reed-Solomon FEC and AES-CBC decryption, yielding
//! payloads (Opus, or a passthrough codec's: see [`passthrough`]) in order with a marker for
//! each packet that could not be recovered. Decoding belongs to the app.
//!
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors):
//! `RtpAudioQueue.c` and the receive and decrypt steps of `AudioStream.c`, with Nightjar's
//! patches. `protocol/difftest` checks it against that C.
//! Modified 2026-12-27 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to check for a drained socket after a block of live audio.
//! Modified 2026-12-29 by [Rubylight](https://github.com/RamazanKara/Rubylight) to drain borrowed packets.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) to probe for drained Dolby bursts.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) for timed audio recovery.

pub use nightjar_engine::audio::*;
mod queue;

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockDecryptMut, KeyInit};
use cbc::cipher::InnerIvInit;

use queue::{AddResult, AudioQueue, Queued, RTP_PAYLOAD_TYPE_AUDIO, RtpHeader};

/// Datagrams are read into a buffer of this size, as in the C core.
pub const MAX_PACKET_SIZE: usize = 1400;
/// The read buffer while AC3 or E-AC3 frames come unchunked, one whole frame per datagram (see
/// [`AudioReceiver::unchunked_frames`]): the longest frame there is (E-AC3's 4096 bytes) with
/// room for the RTP and FEC headers and the encryption padding. A 640 kbit/s AC3 frame is
/// 2560 bytes, 2588 encrypted with its RTP header, which [`MAX_PACKET_SIZE`] would cut.
pub const MAX_UNCHUNKED_PACKET_SIZE: usize = 4096 + 64;
/// Discard at most half a second of audio queued during connection setup.
const INITIAL_DROP_MS: u32 = 500;

/// `remoteInputAesKey` and `remoteInputAesIv` when the host encrypts audio.
#[derive(Clone, Debug)]
pub struct AudioEncryption {
    pub key: [u8; 16],
    /// Only the first four bytes (the key id, big endian) are used.
    pub iv: [u8; 16],
}

#[derive(Clone, Debug)]
pub struct AudioConfig {
    /// Negotiated Opus packet duration (`AudioPacketDuration`), usually 5, 10 or 20 ms.
    pub packet_duration_ms: u32,
    pub encryption: Option<AudioEncryption>,
}

/// How an encrypted audio stream's packets are opened: legacy Moonlight AES-128-CBC or
/// authenticated AEAD (`x-rl-audio.aead:1`) with sliding replay protection.
enum AudioDecryptor {
    Cbc(Box<aes::Aes128>, u32),
    Aead(Box<rubylight_wire::aead_media::AudioAeadOpener>),
}

/// The audio receive path of one stream. No sockets or threads: feed it each datagram.
pub struct AudioReceiver {
    queue: AudioQueue,
    decryptor: Option<AudioDecryptor>,
    packets_to_drop: u32,
    /// Read clock and remaining packets when the current run of paced audio began.
    paced_since: Option<(u64, u32)>,
    received_data: bool,
    plain: Vec<u8>,
    /// AC3 and E-AC3 streams: the frames their packets carry.
    frames: Option<Frames>,
    /// The longest datagram read: [`MAX_PACKET_SIZE`], or [`MAX_UNCHUNKED_PACKET_SIZE`].
    max_packet: usize,
}

/// How an AC3 or E-AC3 stream's packets carry its frames.
enum Frames {
    /// Rubylight's numbered chunks (`audio_ext::ChunkHeader`), put back together.
    Chunks(passthrough::FrameAssembler),
    /// One whole frame per packet, without a chunk header.
    Unchunked(passthrough::UnchunkedFrames),
}

impl AudioReceiver {
    pub fn new(config: AudioConfig) -> Self {
        Self {
            queue: AudioQueue::new(config.packet_duration_ms),
            decryptor: config.encryption.map(|e| {
                AudioDecryptor::Cbc(
                    Box::new(aes::Aes128::new(&e.key.into())),
                    u32::from_be_bytes([e.iv[0], e.iv[1], e.iv[2], e.iv[3]]),
                )
            }),
            packets_to_drop: INITIAL_DROP_MS / config.packet_duration_ms.max(1),
            paced_since: None,
            received_data: false,
            plain: Vec::with_capacity(MAX_PACKET_SIZE + 16),
            frames: None,
            max_packet: MAX_PACKET_SIZE,
        }
    }

    /// Switches encrypted audio decryption from legacy AES-128-CBC to authenticated AEAD
    /// (`x-rl-audio.aead:1`) with replay protection and AAD-bound 12-byte RTP headers.
    pub fn enable_aead(
        &mut self,
        suite: rubylight_wire::aead_media::MediaSuite,
        key: [u8; 16],
        key_id: u32,
    ) {
        self.decryptor = Some(AudioDecryptor::Aead(Box::new(
            rubylight_wire::aead_media::AudioAeadOpener::new(suite, &key, key_id),
        )));
        self.queue.set_authenticated_aead(true);
    }

    /// Sets the RTP timestamp step per audio packet when it differs from `packet_duration_ms`
    /// (e.g. Hi-Res PCM stepping by `samples_per_frame`) so RS-FEC recovery reconstructs exact
    /// RTP headers for AEAD AAD authentication.
    pub fn set_timestamp_step(&mut self, step: u32) {
        self.queue.set_timestamp_step(step);
    }

    /// Sets the true packet duration in microseconds (for Hi-Res PCM streams where packet
    /// durations are sub-millisecond or non-integer ms) so FEC recovery wait budgets and the
    /// initial backlog drop window match the stream's true cadence.
    pub fn set_packet_duration_us(&mut self, duration_us: u32) {
        let duration_us = duration_us.max(1);
        self.queue.set_packet_duration_us(duration_us);
        if !self.received_data {
            self.packets_to_drop = (INITIAL_DROP_MS * 1000) / duration_us;
        }
    }

    /// An AC3 or E-AC3 stream: `receive` hands on whole frames, put together from their
    /// chunks, and [`AudioOutput::Lost`] once per frame lost.
    pub fn assemble_frames(&mut self) {
        self.frames = Some(Frames::Chunks(passthrough::FrameAssembler::default()));
        self.queue.frames_in_chunks();
    }

    /// An AC3 or E-AC3 stream whose host sends each frame whole in one datagram, without a
    /// chunk header (negotiated with the `x-ss-audio` RTSP lines, `rtsp::dolby_ss`): `receive`
    /// reads datagrams up to [`MAX_UNCHUNKED_PACKET_SIZE`] and hands on each packet that is a
    /// frame, [`AudioOutput::Lost`] for one that is lost or is not a frame. One packet per 32 ms
    /// frame keeps the queue's Opus pacing, so it is not told the frames come in chunks.
    pub fn unchunked_frames(&mut self) {
        self.frames = Some(Frames::Unchunked(passthrough::UnchunkedFrames::default()));
        self.max_packet = MAX_UNCHUNKED_PACKET_SIZE;
        self.plain.reserve(MAX_UNCHUNKED_PACKET_SIZE + 16);
    }

    /// The longest datagram `receive` reads whole; the socket's reads should take as much.
    pub fn max_packet_size(&self) -> usize {
        self.max_packet
    }

    /// Read-only cryptographic verification of an AEAD audio RTP datagram under this stream's
    /// key. Returns `false` for unencrypted or legacy CBC streams, parity packets, replays, or
    /// any tampered/wrong-key datagram without mutating receiver state or statistics.
    pub(crate) fn authenticate_datagram(&self, datagram: &[u8]) -> bool {
        let Some(AudioDecryptor::Aead(opener)) = &self.decryptor else {
            return false;
        };
        let datagram = &datagram[..datagram.len().min(self.max_packet)];
        if datagram.len() < 12 {
            return false;
        }
        let header = RtpHeader::parse(datagram);
        header.packet_type == RTP_PAYLOAD_TYPE_AUDIO && opener.verify_rtp(datagram)
    }

    /// Processes one datagram received at `now_us` (monotonic microseconds) and passes the
    /// packets now due to `out`.
    pub fn receive(&mut self, datagram: &[u8], now_us: u64, out: &mut impl FnMut(AudioOutput<'_>)) {
        self.process(Some(datagram), now_us, out);
    }

    pub(crate) fn deadline_us(&self) -> Option<u64> {
        self.queue.deadline_us()
    }

    pub(crate) fn expire(&mut self, now_us: u64, out: &mut impl FnMut(AudioOutput<'_>)) {
        self.process(None, now_us, out);
    }

    // Timed releases must pass through the same decryption and Dolby assembly as arrivals.
    fn process(
        &mut self,
        packet: Option<&[u8]>,
        now_us: u64,
        out: &mut impl FnMut(AudioOutput<'_>),
    ) {
        match self.frames.take() {
            Some(Frames::Chunks(mut frames)) => {
                self.receive_packets(packet, now_us, &mut |output| frames.push(output, out));
                self.frames = Some(Frames::Chunks(frames));
            }
            Some(Frames::Unchunked(mut frames)) => {
                self.receive_packets(packet, now_us, &mut |output| frames.push(output, out));
                self.frames = Some(Frames::Unchunked(frames));
            }
            None => self.receive_packets(packet, now_us, out),
        }
    }

    fn receive_packets(
        &mut self,
        datagram: Option<&[u8]>,
        now_us: u64,
        out: &mut impl FnMut(AudioOutput<'_>),
    ) {
        let Some(datagram) = datagram else {
            self.queue.expire(now_us);
            self.drain_ready(out);
            return;
        };
        let datagram = &datagram[..datagram.len().min(self.max_packet)];
        if datagram.len() < 12 {
            return;
        }
        let header = RtpHeader::parse(datagram);
        let pre_decrypted = if let Some(AudioDecryptor::Aead(opener)) = self.decryptor.as_mut()
            && header.packet_type == RTP_PAYLOAD_TYPE_AUDIO
        {
            let seq64 = (u64::from(header.ssrc) << 16) | u64::from(header.seq);
            if !opener.replay_window().would_accept(seq64) {
                return;
            }
            if opener.open_rtp(datagram, &mut self.plain).is_err() {
                self.queue.stats.decrypt_failures += 1;
                return;
            }
            if self.plain.is_empty() {
                self.queue.stats.packet_count_invalid += 1;
                return;
            }
            true
        } else {
            // A zero-byte payload is not audio (moonlight-common-c 412c37d, GPL-3.0), nor a sign that it began.
            if header.packet_type == RTP_PAYLOAD_TYPE_AUDIO && datagram.len() == 12 {
                self.queue.stats.packet_count_invalid += 1;
                return;
            }
            false
        };

        if pre_decrypted || self.decryptor.is_none() || header.packet_type == RTP_PAYLOAD_TYPE_AUDIO
        {
            self.received_data = true;
        }
        if self.packets_to_drop > 0 {
            if header.packet_type == RTP_PAYLOAD_TYPE_AUDIO {
                self.packets_to_drop -= 1;
            }
            return;
        }

        let plain = pre_decrypted.then_some(self.plain.as_slice());
        match self.queue.add_packet(&header, datagram, plain, now_us) {
            AddResult::HandleNow => {
                if pre_decrypted {
                    out(AudioOutput::Packet(&self.plain));
                } else {
                    Self::play(
                        &mut self.decryptor,
                        &mut self.plain,
                        &mut self.queue.stats,
                        header.seq,
                        datagram,
                        out,
                    );
                }
            }
            AddResult::HandleNowAndDrain => {
                if pre_decrypted {
                    out(AudioOutput::Packet(&self.plain));
                } else {
                    Self::play(
                        &mut self.decryptor,
                        &mut self.plain,
                        &mut self.queue.stats,
                        header.seq,
                        datagram,
                        out,
                    );
                }
                self.drain_ready(out);
            }
            AddResult::Ready => self.drain_ready(out),
            AddResult::Queued => {}
        }
    }

    fn drain_ready(&mut self, out: &mut impl FnMut(AudioOutput<'_>)) {
        self.queue.drain_ready(|next, stats| match next {
            Queued::Lost => out(AudioOutput::Lost),
            Queued::Plain(bytes) => out(AudioOutput::Packet(bytes)),
            Queued::Packet { seq, bytes } => {
                Self::play(&mut self.decryptor, &mut self.plain, stats, seq, bytes, out)
            }
        });
    }

    /// Remaining startup drop budget. Only data packets count, never parity.
    pub(crate) fn startup_packets(&self) -> u32 {
        self.packets_to_drop
    }

    /// A continuous stream may never time out. Stop discarding once accepted audio
    /// has kept pace with socket reads for a full poll interval. Use the read clock
    /// because even stale packets can carry perfectly spaced kernel timestamps.
    /// Return true to check for an empty socket sooner when a full FEC block
    /// has arrived within one packet of the negotiated cadence.
    pub(crate) fn finish_startup_read(&mut self, before: u32, read_us: u64, probing: bool) -> bool {
        let left = self.packets_to_drop;
        if left == 0 || left >= before {
            return left != 0 && probing;
        }
        // Dolby chunks come in bursts. A chunk count cannot tell us the cadence,
        // but the first accepted chunk is enough to probe for an empty socket.
        // Keep dropping subsequent reads (including trailing parity) until then.
        if matches!(self.frames, Some(Frames::Chunks(_))) {
            return true;
        }
        let (start, first) = *self.paced_since.get_or_insert((read_us, left));
        let elapsed = read_us.saturating_sub(start);
        let packet_us = self.queue.packet_duration_us;
        let packets = first - left;
        let drift = (u64::from(packets) * packet_us).abs_diff(elapsed);
        // Allow a 20 ms group of packets and one 5 ms scheduling slip. A burst
        // or a stall restarts the observation, without extending the drop budget.
        if drift > 25_000.max(packet_us) {
            self.paced_since = Some((read_us, left));
        } else if elapsed >= 100_000.max(4 * packet_us) {
            self.packets_to_drop = 0;
        } else {
            // A group can span several reads, including its trailing parity.
            return probing || (packets >= 4 && drift <= packet_us);
        }
        false
    }

    /// Once audio has arrived, an empty receive means there is no backlog left to drop.
    pub fn receive_timeout(&mut self) {
        if self.received_data {
            self.packets_to_drop = 0;
        }
    }

    /// The queue's counts; frames (put together from chunks or not) that were not an AC3 or
    /// E-AC3 frame count as invalid.
    pub fn stats(&self) -> AudioStats {
        let mut stats = self.queue.stats;
        stats.packet_count_invalid += match &self.frames {
            Some(Frames::Chunks(frames)) => frames.invalid,
            Some(Frames::Unchunked(frames)) => frames.invalid,
            None => 0,
        };
        stats
    }

    /// `decodeInputData`: decrypts if needed and hands the Opus payload on.
    fn play(
        decryptor: &mut Option<AudioDecryptor>,
        plain: &mut Vec<u8>,
        stats: &mut AudioStats,
        seq: u16,
        packet: &[u8],
        out: &mut impl FnMut(AudioOutput<'_>),
    ) {
        let payload = &packet[12..];
        if payload.is_empty() {
            stats.packet_count_invalid += 1;
            return;
        }
        let Some(mode) = decryptor.as_mut() else {
            out(AudioOutput::Packet(payload));
            return;
        };
        match mode {
            AudioDecryptor::Cbc(cipher, key_id) => {
                // The IV is the key id plus the sequence number, big endian, then zeros.
                let mut iv = [0u8; 16];
                iv[..4].copy_from_slice(&key_id.wrapping_add(u32::from(seq)).to_be_bytes());
                plain.clear();
                plain.extend_from_slice(payload);
                let cipher =
                    cbc::Decryptor::<&aes::Aes128>::inner_iv_init(cipher.as_ref(), &iv.into());
                match cipher.decrypt_padded_mut::<Pkcs7>(plain) {
                    Ok(opus) if !opus.is_empty() => out(AudioOutput::Packet(opus)),
                    // Decrypted padding alone: a zero-byte packet (moonlight-common-c 4757559).
                    Ok(_) => stats.packet_count_invalid += 1,
                    Err(_) => {
                        stats.decrypt_failures += 1;
                        out(AudioOutput::Lost);
                    }
                }
            }
            AudioDecryptor::Aead(opener) => match opener.open_rtp(packet, plain) {
                Ok((_, _, opus)) if !opus.is_empty() => out(AudioOutput::Packet(opus)),
                Ok(_) => stats.packet_count_invalid += 1,
                Err(_) => {
                    stats.decrypt_failures += 1;
                    out(AudioOutput::Lost);
                }
            },
        }
    }
}

#[cfg(test)]
mod tests;
