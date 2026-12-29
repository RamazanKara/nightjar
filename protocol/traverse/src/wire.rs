//! Datagrams on a punched path. Every one is sealed with ChaCha20-Poly1305 under a key per
//! direction ([`crate::record::PathKeys`]), so only the paired device and its host can speak on
//! the path, and nothing on the way reads it.
//!
//! | Off | Len | Field |
//! |---|---|---|
//! | 0 | 3 | magic `A7 52 4C` |
//! | 3 | 1 | version 1 |
//! | 4 | 1 | kind ([`Kind`]) |
//! | 5 | 1 | channel: the media stream of a [`Kind::Media`] datagram |
//! | 6 | 2 | reserved, 0 |
//! | 8 | 8 | path tag: which device and host session |
//! | 16 | 8 | sequence number, per sender and direction, strictly increasing |
//! | 24 | 16 | punches only: the device's session nonce, in the clear |
//! | .. | .. | ciphertext, then the 16-byte tag; the AAD is every byte before it |
//!
//! A device's punch carries its clock, unix seconds big-endian, as the payload ([`punch_stamp`],
//! [`punch_time`]); the host takes a fresh, newer one as proof that the device started again and
//! replaces the path of its older session. Peers that send no payload (older ones), or read none,
//! interoperate: their paths are replaced by the DHT record instead.
//!
//! The nonce is the sequence number (big-endian) and four zero bytes; the keys differ per
//! direction and per connection, so no nonce repeats under a key. STUN starts with `00..3F`,
//! OpenDHT MessagePack maps start with `80..8F`, `DE` or `DF`, and wire datagrams start with
//! `A7`, so the three share one socket without ambiguity.

use crate::crypto::{Aead, Key, TAG_BYTES};
use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

pub const MAGIC: [u8; 3] = [0xa7, b'R', b'L'];
pub const VERSION: u8 = 1;
pub const HEADER_BYTES: usize = 24;
pub const SESSION_BYTES: usize = 16;
/// The bytes a sealed datagram adds to its payload (punches add [`SESSION_BYTES`] more).
pub const OVERHEAD: usize = HEADER_BYTES + TAG_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Opens the path: sent to every candidate address until one answers.
    Punch = 1,
    /// Answers a punch, to the address it came from.
    PunchAck = 2,
    /// A segment of the reliable stream layer ([`crate::stream`]).
    Stream = 3,
    /// A media datagram for the channel's port, forwarded as it came.
    Media = 4,
    /// The sender ends the path.
    Close = 5,
    /// Keeps the NATs' mappings open while the path is idle.
    Keepalive = 6,
    /// A device asks a wake relay to wake its PC ([`crate::wake_relay::WakeRequest`]).
    WakeRequest = 7,
    /// A wake relay's answer, always shorter than the request ([`crate::wake_relay::WakeStatus`]).
    WakeStatus = 8,
}

impl Kind {
    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Kind::Punch,
            2 => Kind::PunchAck,
            3 => Kind::Stream,
            4 => Kind::Media,
            5 => Kind::Close,
            6 => Kind::Keepalive,
            7 => Kind::WakeRequest,
            8 => Kind::WakeStatus,
            _ => return None,
        })
    }
    fn carries_session(self) -> bool {
        matches!(self, Kind::Punch | Kind::PunchAck)
    }
}

/// The media channels, in the order of [`crate::record::Ports`]' media ports.
pub const CHANNEL_VIDEO: u8 = 0;
pub const CHANNEL_AUDIO: u8 = 1;
pub const CHANNEL_CONTROL: u8 = 2;
pub const CHANNEL_MIC: u8 = 3;
pub const CHANNELS: usize = 4;

pub fn is_wire(datagram: &[u8]) -> bool {
    datagram.len() >= OVERHEAD && datagram[..3] == MAGIC && datagram[3] == VERSION
}

/// The path tag of a datagram, before it is opened.
pub fn tag(datagram: &[u8]) -> Option<[u8; 8]> {
    is_wire(datagram).then(|| datagram[8..16].try_into().unwrap())
}

/// The device's session nonce a punch carries, before it is opened: the host needs it to make
/// the keys that open it.
pub fn punch_session(datagram: &[u8]) -> Option<[u8; SESSION_BYTES]> {
    if !is_wire(datagram) || !Kind::from_byte(datagram[4]).is_some_and(Kind::carries_session) {
        return None;
    }
    datagram
        .get(HEADER_BYTES..HEADER_BYTES + SESSION_BYTES)
        .map(|bytes| bytes.try_into().unwrap())
}

/// The payload a device's punch carries: its clock in unix seconds.
pub fn punch_stamp(unix: u64) -> [u8; 8] {
    unix.to_be_bytes()
}

/// The device's clock a punch's opened payload holds; None for a punch without one.
pub fn punch_time(payload: &[u8]) -> Option<u64> {
    <[u8; 8]>::try_from(payload).ok().map(u64::from_be_bytes)
}

fn nonce(seq: u64) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[..8].copy_from_slice(&seq.to_be_bytes());
    nonce
}

/// One direction's sending side. Shared between threads: the sequence number is atomic.
pub struct Sealer {
    key: Aead,
    tag: [u8; 8],
    seq: AtomicU64,
    session: [u8; SESSION_BYTES],
}

impl Sealer {
    /// `session` is the device's session nonce, which punches carry.
    pub fn new(key: &Key, tag: [u8; 8], session: [u8; SESSION_BYTES]) -> Self {
        Self::starting_at(key, tag, session, 1)
    }

    /// [`Sealer::new`] counting from `first` (at least 1). A side that may make the sealer of
    /// one key again gives each its own range, so no nonce repeats under that key.
    pub fn starting_at(key: &Key, tag: [u8; 8], session: [u8; SESSION_BYTES], first: u64) -> Self {
        Self {
            key: Aead::new(key),
            tag,
            seq: AtomicU64::new(first.max(1)),
            session,
        }
    }

    pub fn seal(&self, kind: Kind, channel: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        self.seal_into(kind, channel, payload, &mut out);
        out
    }

    /// [`Sealer::seal`] into `out`, which is cleared first: a buffer kept for every datagram
    /// allocates only when it grows.
    pub fn seal_into(&self, kind: Kind, channel: u8, payload: &[u8], out: &mut Vec<u8>) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let session = if kind.carries_session() {
            SESSION_BYTES
        } else {
            0
        };
        out.clear();
        out.reserve(OVERHEAD + session + payload.len());
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        out.push(kind as u8);
        out.push(channel);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&self.tag);
        out.extend_from_slice(&seq.to_be_bytes());
        if kind.carries_session() {
            out.extend_from_slice(&self.session);
        }
        let aad_bytes = out.len();
        out.extend_from_slice(payload);
        self.key.seal_after(nonce(seq), out, aad_bytes);
    }

    /// Seals a [`Kind::Media`] datagram directly inside `buf`, where the caller has
    /// placed `payload_len` plaintext bytes at `buf[HEADER_BYTES..HEADER_BYTES + payload_len]`.
    /// Writes the 24-byte header at `0..HEADER_BYTES`, encrypts the payload in place, and
    /// writes the 16-byte tag at `HEADER_BYTES + payload_len..OVERHEAD + payload_len`.
    /// Returns the total sealed datagram length (`OVERHEAD + payload_len`).
    pub fn seal_media_in_place(&self, channel: u8, buf: &mut [u8], payload_len: usize) -> usize {
        let total = OVERHEAD + payload_len;
        assert!(
            buf.len() >= total,
            "buffer too small for sealed media datagram"
        );
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        buf[0..3].copy_from_slice(&MAGIC);
        buf[3] = VERSION;
        buf[4] = Kind::Media as u8;
        buf[5] = channel;
        buf[6] = 0;
        buf[7] = 0;
        buf[8..16].copy_from_slice(&self.tag);
        buf[16..24].copy_from_slice(&seq.to_be_bytes());
        self.key
            .seal_slice(nonce(seq), buf, HEADER_BYTES, payload_len);
        total
    }
}

/// How many sequence numbers behind the newest the replay window still takes. All channels
/// share one sequence, and a 4K frame with its FEC runs to hundreds of datagrams, so a window of
/// 64 would drop video datagrams that audio or control overtook; reordering across a
/// tunneled path can grow far past that, so the window covers 8192 behind the newest.
const WINDOW_BITS: u64 = 8192;
const WINDOW_WORDS: usize = (WINDOW_BITS / 64) as usize;
/// An 8192-bit window can straddle `WINDOW_WORDS + 1 = 129` distinct 64-bit words simultaneously
/// (e.g. `seq = 1` in word 0 and `seq = 8192` in word 128); round up to the next power of two so
/// modular ring indexing never aliases live words and compiles to a bitmask.
const RING_WORDS: usize = (WINDOW_WORDS + 1).next_power_of_two();

/// One direction's receiving side, with a replay window.
pub struct Opener {
    key: Aead,
    tag: [u8; 8],
    highest: u64,
    /// Modular ring buffer indexed by `(seq >> 6) & (RING_WORDS - 1)`, bit `seq & 63`.
    window: [u64; RING_WORDS],
}

/// What an opened datagram holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub kind: Kind,
    pub channel: u8,
    pub payload: Vec<u8>,
}

impl Opener {
    pub fn new(key: &Key, tag: [u8; 8]) -> Self {
        Self {
            key: Aead::new(key),
            tag,
            highest: 0,
            window: [0; RING_WORDS],
        }
    }

    /// Opens a datagram for this path; None when it is not this path's, does not authenticate
    /// or repeats one already taken.
    pub fn open(&mut self, datagram: &[u8]) -> Option<Opened> {
        let (kind, seq, aad_bytes) = self.check(datagram)?;
        let mut body = datagram[aad_bytes..].to_vec();
        if !self.key.open(nonce(seq), &datagram[..aad_bytes], &mut body) {
            return None;
        }
        self.accept(seq);
        Some(Opened {
            kind,
            channel: datagram[5],
            payload: body,
        })
    }

    /// [`Opener::open`] where the datagram lies: decrypts its body in place and returns its
    /// kind, its channel and where in `datagram` the payload now is. Allocates nothing.
    pub fn open_in_place(&mut self, datagram: &mut [u8]) -> Option<(Kind, u8, Range<usize>)> {
        let (kind, seq, aad_bytes) = self.check(datagram)?;
        let (aad, body) = datagram.split_at_mut(aad_bytes);
        let length = self.key.open_slice(nonce(seq), aad, body)?;
        self.accept(seq);
        Some((kind, datagram[5], aad_bytes..aad_bytes + length))
    }

    /// A datagram's kind, sequence number and AAD length, when it is this path's and not taken
    /// yet; it is not authenticated so far.
    fn check(&self, datagram: &[u8]) -> Option<(Kind, u64, usize)> {
        if !is_wire(datagram) || datagram[8..16] != self.tag {
            return None;
        }
        let kind = Kind::from_byte(datagram[4])?;
        let seq = u64::from_be_bytes(datagram[16..24].try_into().unwrap());
        let aad_bytes = HEADER_BYTES
            + if kind.carries_session() {
                SESSION_BYTES
            } else {
                0
            };
        if datagram.len() < aad_bytes + TAG_BYTES || seq == 0 || !self.fresh(seq) {
            return None;
        }
        Some((kind, seq, aad_bytes))
    }

    fn fresh(&self, seq: u64) -> bool {
        if seq > self.highest {
            return true;
        }
        let behind = self.highest - seq;
        behind < WINDOW_BITS && !self.taken(seq)
    }

    fn slot(seq: u64) -> (usize, u64) {
        let word = ((seq >> 6) as usize) & (RING_WORDS - 1);
        let bit = 1u64 << (seq & 63);
        (word, bit)
    }

    fn taken(&self, seq: u64) -> bool {
        let (word, bit) = Self::slot(seq);
        self.window[word] & bit != 0
    }

    fn mark(&mut self, seq: u64) {
        let (word, bit) = Self::slot(seq);
        self.window[word] |= bit;
    }

    fn accept(&mut self, seq: u64) {
        if seq > self.highest {
            self.advance_to(seq);
            self.highest = seq;
        }
        self.mark(seq);
    }

    /// Clears only the ring-buffer words newly entered between `self.highest` and `seq`.
    fn advance_to(&mut self, seq: u64) {
        let prev_word = self.highest >> 6;
        let new_word = seq >> 6;
        let words = new_word - prev_word;
        if words == 0 {
            return;
        }
        if words >= RING_WORDS as u64 {
            self.window.fill(0);
            return;
        }
        for word in (prev_word + 1)..=new_word {
            self.window[(word as usize) & (RING_WORDS - 1)] = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_punch_carries_the_devices_clock() {
        assert_eq!(punch_time(&punch_stamp(1_700_000_000)), Some(1_700_000_000));
        assert_eq!(punch_time(&[]), None);
        assert_eq!(punch_time(&[0; 9]), None);
        let sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        let sealed = sealer.seal(Kind::Punch, 0, &punch_stamp(42));
        let opened = Opener::new(&[1; 32], [2; 8]).open(&sealed).unwrap();
        assert_eq!(punch_time(&opened.payload), Some(42));
    }

    #[test]
    fn datagrams_open_once_and_only_on_their_path() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        let mut opener = Opener::new(&[1; 32], [2; 8]);
        let media = sealer.seal(Kind::Media, CHANNEL_AUDIO, b"opus");
        assert_eq!(media.len(), OVERHEAD + 4);
        assert_eq!(tag(&media), Some([2; 8]));
        assert_eq!(punch_session(&media), None);
        assert_eq!(
            opener.open(&media),
            Some(Opened {
                kind: Kind::Media,
                channel: CHANNEL_AUDIO,
                payload: b"opus".to_vec()
            })
        );
        // A replay is refused.
        assert_eq!(opener.open(&media), None);
        // Another path's key or tag is refused.
        assert_eq!(
            Opener::new(&[9; 32], [2; 8]).open(&sealer.seal(Kind::Stream, 0, b"x")),
            None
        );
        assert_eq!(
            Opener::new(&[1; 32], [7; 8]).open(&sealer.seal(Kind::Stream, 0, b"x")),
            None
        );
        // A changed header byte fails the seal.
        let mut changed = sealer.seal(Kind::Media, CHANNEL_VIDEO, b"frame");
        changed[5] = CHANNEL_MIC;
        assert_eq!(opener.open(&changed), None);
    }

    /// The bytes of a sealed datagram, built from the format above with the AEAD alone.
    fn reference(seq: u64, kind: Kind, channel: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0xa7, b'R', b'L', 1, kind as u8, channel, 0, 0];
        out.extend_from_slice(&[2; 8]);
        out.extend_from_slice(&seq.to_be_bytes());
        if matches!(kind, Kind::Punch | Kind::PunchAck) {
            out.extend_from_slice(&[3; 16]);
        }
        let mut body = payload.to_vec();
        Aead::new(&[1; 32]).seal(nonce(seq), &out, &mut body);
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn sealed_bytes_follow_the_format_whichever_way_they_are_sealed() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        // Leftovers of a longer datagram in the kept buffer are cleared.
        let mut kept = vec![0xee; 3000];
        let cases: [(Kind, u8, &[u8]); 4] = [
            (Kind::Media, CHANNEL_VIDEO, b"frame"),
            (Kind::Punch, 0, b""),
            (Kind::Stream, 0, &[7; 1100]),
            (Kind::Keepalive, 0, b""),
        ];
        let mut seq = 1;
        for (kind, channel, payload) in cases {
            assert_eq!(
                sealer.seal(kind, channel, payload),
                reference(seq, kind, channel, payload)
            );
            sealer.seal_into(kind, channel, payload, &mut kept);
            assert_eq!(kept, reference(seq + 1, kind, channel, payload));
            seq += 2;
        }
    }

    #[test]
    fn seal_media_in_place_matches_seal_into_byte_for_byte() {
        let expected_sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        let inplace_sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        let mut expected = Vec::new();
        let payloads: [(u8, &[u8]); 4] = [
            (CHANNEL_VIDEO, b""),
            (CHANNEL_AUDIO, b"opus-frame"),
            (CHANNEL_CONTROL, &[0x5a; 257]),
            (CHANNEL_MIC, &[0xa5; 1400]),
        ];
        for (channel, payload) in payloads {
            expected_sealer.seal_into(Kind::Media, channel, payload, &mut expected);
            // Dirty buffer around the payload region ensures header and tag bytes are fully written.
            let mut buf = vec![0xee; OVERHEAD + payload.len() + 32];
            buf[HEADER_BYTES..HEADER_BYTES + payload.len()].copy_from_slice(payload);
            let total = inplace_sealer.seal_media_in_place(channel, &mut buf, payload.len());
            assert_eq!(total, expected.len());
            assert_eq!(&buf[..total], expected.as_slice());
        }
    }

    #[test]
    fn opening_in_place_agrees_with_opening_a_copy() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        let mut datagrams: Vec<Vec<u8>> = vec![
            sealer.seal(Kind::Media, CHANNEL_AUDIO, b"opus"),
            sealer.seal(Kind::Punch, 0, b""),
            sealer.seal(Kind::Stream, 0, &[9; 1100]),
        ];
        // A replay, a changed byte, another path's tag, and one cut short.
        datagrams.push(datagrams[0].clone());
        let mut changed = sealer.seal(Kind::Media, CHANNEL_VIDEO, b"frame");
        changed[30] ^= 1;
        datagrams.push(changed);
        datagrams.push(Sealer::new(&[1; 32], [7; 8], [3; 16]).seal(Kind::Stream, 0, b"x"));
        datagrams.push(sealer.seal(Kind::Keepalive, 0, b"")[..OVERHEAD - 1].to_vec());
        let mut copy = Opener::new(&[1; 32], [2; 8]);
        let mut in_place = Opener::new(&[1; 32], [2; 8]);
        for datagram in &datagrams {
            let opened = copy.open(datagram);
            let mut buffer = datagram.clone();
            let placed = in_place
                .open_in_place(&mut buffer)
                .map(|(kind, channel, range)| Opened {
                    kind,
                    channel,
                    payload: buffer[range].to_vec(),
                });
            assert_eq!(placed, opened);
        }
        assert_eq!(copy.highest, in_place.highest);
        assert_eq!(copy.window, in_place.window);
    }

    #[test]
    fn punches_carry_the_device_session_in_the_clear() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [3; 16]);
        let punch = sealer.seal(Kind::Punch, 0, &[]);
        assert_eq!(punch_session(&punch), Some([3; 16]));
        let mut opener = Opener::new(&[1; 32], [2; 8]);
        assert_eq!(
            opener.open(&punch).map(|opened| opened.kind),
            Some(Kind::Punch)
        );
        // The session is authenticated: another one in its place fails.
        let mut forged = sealer.seal(Kind::Punch, 0, &[]);
        forged[HEADER_BYTES] ^= 1;
        assert_eq!(opener.open(&forged), None);
    }

    #[test]
    fn late_datagrams_within_the_window_still_open() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [0; 16]);
        let datagrams: Vec<Vec<u8>> = (0..100)
            .map(|_| sealer.seal(Kind::Media, 0, b"x"))
            .collect();
        let mut opener = Opener::new(&[1; 32], [2; 8]);
        assert!(opener.open(&datagrams[80]).is_some());
        assert!(opener.open(&datagrams[50]).is_some());
        assert!(opener.open(&datagrams[50]).is_none());
        assert!(opener.open(&datagrams[10]).is_some());
        assert!(opener.open(&datagrams[10]).is_none());
        assert!(opener.open(&datagrams[99]).is_some());
        assert!(!is_wire(b"d1:t2:aae"));
    }

    #[test]
    fn datagrams_far_behind_open_once_and_too_old_ones_never() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [0; 16]);
        let datagrams: Vec<Vec<u8>> = (0..1200)
            .map(|n| sealer.seal(Kind::Media, (n % 4) as u8, &[n as u8; 3]))
            .collect();
        let mut opener = Opener::new(&[1; 32], [2; 8]);
        // The newest first, then 200 behind it, across several word boundaries.
        assert!(opener.open(&datagrams[300]).is_some());
        assert!(opener.open(&datagrams[100]).is_some());
        assert!(opener.open(&datagrams[100]).is_none());
        for n in (101..300).rev() {
            assert!(opener.open(&datagrams[n]).is_some(), "{n}");
        }
        for (n, datagram) in datagrams.iter().enumerate().take(301).skip(100) {
            assert!(opener.open(datagram).is_none(), "{n}");
        }
        // Moving on by 70 and by 130 keeps what was taken.
        assert!(opener.open(&datagrams[370]).is_some());
        assert!(opener.open(&datagrams[300]).is_none());
        assert!(opener.open(&datagrams[500]).is_some());
        assert!(opener.open(&datagrams[100]).is_none());
        assert!(opener.open(&datagrams[370]).is_none());
        assert!(opener.open(&datagrams[50]).is_some());
        assert!(opener.open(&datagrams[50]).is_none());
        // 512 behind is well inside the widened window now.
        assert!(opener.open(&datagrams[1100]).is_some());
        assert!(opener.open(&datagrams[1100 - 512]).is_some());
        assert!(opener.open(&datagrams[1100 - 512]).is_none(), "a replay");
        assert!(opener.open(&datagrams[1100 - 511]).is_some());
        // Moving on by 99 keeps what was taken.
        assert!(opener.open(&datagrams[1199]).is_some());
        assert!(opener.open(&datagrams[1100]).is_none());
        assert!(opener.open(&datagrams[1150]).is_some());
    }

    #[test]
    fn datagrams_within_the_widened_window_still_open() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [0; 16]);
        let datagrams: Vec<Vec<u8>> = (0..9000)
            .map(|n| sealer.seal(Kind::Media, (n % 4) as u8, &[n as u8; 3]))
            .collect();
        let mut opener = Opener::new(&[1; 32], [2; 8]);
        // Newest (sequence 9000) first, then the edges of the 8192 window:
        // 8191 behind still opens, 8192 behind is too old to tell from a replay.
        assert!(opener.open(&datagrams[8999]).is_some());
        assert!(opener.open(&datagrams[8999 - 8191]).is_some());
        assert!(opener.open(&datagrams[8999 - 8191]).is_none(), "a replay");
        assert!(opener.open(&datagrams[8999 - 8192]).is_none());
        // Far inside the window, across many word boundaries.
        assert!(opener.open(&datagrams[8999 - 4000]).is_some());
        assert!(opener.open(&datagrams[8999 - 512]).is_some());
    }

    #[test]
    fn ring_window_handles_exact_8192_boundary_and_wraparound() {
        let sealer = Sealer::new(&[1; 32], [2; 8], [0; 16]);
        let mut opener = Opener::new(&[1; 32], [2; 8]);
        let seq1 = sealer.seal(Kind::Media, 0, b"a");
        assert!(opener.open(&seq1).is_some());
        // Advance straight to seq 8192 (exact 8191 behind seq 1): seq 1 must remain recorded
        // (not overwritten by word 128) so replaying seq 1 is rejected.
        for _ in 2..8192 {
            let _ = sealer.seal(Kind::Media, 0, b"skip");
        }
        let seq8192 = sealer.seal(Kind::Media, 0, b"b");
        assert!(opener.open(&seq8192).is_some());
        assert!(
            opener.open(&seq1).is_none(),
            "seq 1 replay must be rejected at highest=8192"
        );

        // Advance across a full 256-word ring cycle (> 16,384 packets) and verify stale bits from
        // the earlier epoch are cleared cleanly so new sequences at the same slot open once.
        for _ in 8193..16_385 {
            let _ = sealer.seal(Kind::Media, 0, b"skip");
        }
        let seq16385 = sealer.seal(Kind::Media, 0, b"c");
        assert!(opener.open(&seq16385).is_some());
        assert!(opener.open(&seq16385).is_none());

        // Advancing by more than RING_WORDS words in a single jump clears the entire ring.
        for _ in 16_386..40_000 {
            let _ = sealer.seal(Kind::Media, 0, b"skip");
        }
        let seq40000 = sealer.seal(Kind::Media, 0, b"d");
        let seq40001 = sealer.seal(Kind::Media, 0, b"e");
        assert!(opener.open(&seq40001).is_some());
        assert!(opener.open(&seq40000).is_some());
        assert!(opener.open(&seq40000).is_none());
    }
}
