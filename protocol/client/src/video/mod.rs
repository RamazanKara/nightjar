//! Video receive: RTP reordering, FEC block recovery and frame reassembly for H.264, HEVC, AV1
//! and PyroWave, plus the loss and RFI decisions the control stream acts on.
//!
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors):
//! `VideoStream.c` (receive and decryption), `RtpVideoQueue.c` and `VideoDepacketizer.c`, with
//! Nightjar's patches and its `android_rtp_video.c` and `android_depacketizer.c` wrappers
//! (PyroWave records). Golden tests track the intentional recovery differences.
//!
//! [`VideoReceiver`] has no sockets or threads. Feed it each datagram with its receive time;
//! it hands completed frames and control-stream signals to a [`VideoSink`].
//! Modified 2026-12-21 for in-place receive buffers in RamazanKara's
//! Rubylight (<https://github.com/RamazanKara/Rubylight>). On 2026-12-29, add the decoded
//! key frame signal for paced recovery. On 2026-12-30, identify frames skipped before startup
//! and leave out picture numbers that cannot belong to the stream.

pub mod crop;
mod decrypt;
mod depacketizer;
mod numbers;
mod queue;

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use depacketizer::Depacketizer;
use numbers::{NumberCheck, Progress, Verdict};
use queue::RtpQueue;

pub use queue::FEC_STATUS_TYPE;

pub const VIDEO_FORMAT_MASK_H264: u32 = 0x000F;
pub const VIDEO_FORMAT_MASK_H265: u32 = 0x0F00;
pub const VIDEO_FORMAT_MASK_AV1: u32 = 0xF000;
pub const VIDEO_FORMAT_MASK_PYROWAVE: u32 = 0x0F_0000;

pub const COLORSPACE_REC_601: u8 = 0;
pub const COLORSPACE_REC_709: u8 = 1;
pub const COLORSPACE_REC_2020: u8 = 2;

/// RTP header plus the extension the host always sends.
pub const MAX_RTP_HEADER_SIZE: usize = 16;
/// `ENC_VIDEO_HEADER`: IV, frame number and GCM tag before each encrypted packet.
pub const ENC_VIDEO_HEADER_SIZE: usize = 32;

/// The video socket's receive buffer size: 4096 packets (~5.6 MiB at 1392 B), or about 120 ms at
/// the stream's bitrate when that is more, capped at 64 MiB (Nightjar's `videoRecvBufferSize`).
/// Gives 200–500+ Mbps 4K IDR bursts headroom against brief OS/decoder stalls; the OS may grant less.
pub fn recv_buffer_size(bitrate_kbps: u32, packet_size: usize) -> usize {
    let packets = 4096 * (packet_size + MAX_RTP_HEADER_SIZE) as u64;
    let burst = u64::from(bitrate_kbps) * 1000 / 8 * 120 / 1000;
    packets.max(burst).min(64 * 1024 * 1024) as usize
}

/// Session parameters the receiver needs, as negotiated over RTSP.
#[derive(Clone, Debug)]
pub struct VideoConfig {
    /// The negotiated `VIDEO_FORMAT_*` value (PyroWave formats included).
    pub format: u32,
    /// `StreamConfig.packetSize`: video payload bytes per packet, excluding the RTP header.
    pub packet_size: usize,
    /// The host's version quad from serverinfo; Sunshine-derived hosts have a negative fourth part.
    pub app_version: [i32; 4],
    /// Reference frame invalidation is supported by both the host and the decoder.
    pub rfi: bool,
    /// The host sends PyroWave record framing (PyroWave negotiated and the host advertises it).
    pub pyrowave_records: bool,
    /// `StreamConfig.colorSpace`, reported on SDR frames.
    pub colorspace: u8,
    /// The `remoteInputAesKey` when the host encrypts video (`SS_ENC_VIDEO`).
    pub encryption_key: Option<[u8; 16]>,
    /// The decoder takes the packets of a PyroWave records envelope as they arrive
    /// ([`VideoSink::chunk`]), ahead of the completed [`Frame`]. Ignored without
    /// `pyrowave_records`; the frames themselves are the same either way.
    pub early_chunks: bool,
    /// Negotiated capture-timing extension (`x-ml-video.captureTiming:1`): each short video frame
    /// header has an 8-byte LE host capture-start timestamp (us) appended.
    pub capture_timing: bool,
}

impl VideoConfig {
    fn at_least(&self, major: i32, minor: i32, patch: i32) -> bool {
        let v = &self.app_version;
        v[0] > major || (v[0] == major && (v[1] > minor || (v[1] == minor && v[2] >= patch)))
    }

    pub(crate) fn sunshine(&self) -> bool {
        self.app_version[3] < 0
    }

    fn codec(&self) -> Codec {
        if self.format & VIDEO_FORMAT_MASK_H264 != 0 {
            Codec::H264
        } else if self.format & VIDEO_FORMAT_MASK_H265 != 0 {
            Codec::Hevc
        } else {
            Codec::Opaque
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codec {
    H264,
    Hevc,
    /// AV1 and PyroWave: passed through without parsing.
    Opaque,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameType {
    /// References earlier frames.
    #[default]
    P = 0,
    /// A key frame. For H.264 and HEVC it starts with the parameter set buffers.
    Idr = 1,
}

/// `BUFFER_TYPE_*`: what a buffer of an H.264 or HEVC frame holds. Other codecs only use
/// `PicData`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferType {
    PicData = 0,
    Sps = 1,
    Pps = 2,
    Vps = 3,
}

/// One buffer of a frame, a range of [`Frame::data`]. Decoders that take parameter sets
/// separately submit `Sps`, `Pps` and `Vps` buffers on their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameBuffer {
    pub kind: BufferType,
    pub range: Range<usize>,
}

/// A completed frame, the `DECODE_UNIT` equivalent.
#[derive(Debug, Default)]
pub struct Frame {
    pub number: u32,
    pub frame_type: FrameType,
    /// True when the frame header marked type `5` (first frame after reference invalidation /
    /// acked LTR repair anchor).
    pub after_invalidation: bool,
    /// True when the wire packet header marked this frame as a long-term reference (`0x01`)
    /// awaiting decoder confirmation (`0x0350` `SS_LTR_FRAME_ACK`).
    pub ltr: bool,
    /// Host processing latency in 1/10 ms; zero when the host does not report it.
    pub host_processing_latency: u16,
    /// Receive time of the frame's first FEC block, in the caller's microsecond clock.
    pub receive_time_us: u64,
    /// When the frame was completed.
    pub enqueue_time_us: u64,
    /// Presentation time from the RTP timestamp, in microseconds.
    pub presentation_time_us: u64,
    /// The RTP timestamp in 90 kHz units.
    pub rtp_timestamp: u32,
    /// Host capture-start timestamp in microseconds (on the host's capture-clock domain) when
    /// negotiated capture timing is active; 0 when unavailable.
    pub capture_start_host_us: u64,
    pub hdr_active: bool,
    pub colorspace: u8,
    data: FrameBytes,
    buffers: Vec<FrameBuffer>,
}

impl Frame {
    /// All buffers back to back.
    pub fn data(&self) -> &[u8] {
        self.data.as_slice()
    }

    /// The frame's bytes as a reference a decoder can keep past the call that submits the frame
    /// (FFmpeg's reference-counted packets), with [`FRAME_PADDING`] zero bytes after them. Bytes
    /// still held when the frame is recycled are not reused: they are freed when the last holder
    /// lets go, and the pool makes up for them.
    pub fn shared_data(&self) -> FrameBytes {
        self.data.clone()
    }

    pub fn buffers(&self) -> &[FrameBuffer] {
        &self.buffers
    }

    /// Each buffer's type and bytes, in order.
    pub fn buffer_slices(&self) -> impl Iterator<Item = (BufferType, &[u8])> {
        let data = self.data.as_slice();
        self.buffers
            .iter()
            .map(move |b| (b.kind, &data[b.range.clone()]))
    }
}

/// Zero bytes after every completed frame's data, inside its allocation: FFmpeg's
/// `AV_INPUT_BUFFER_PADDING_SIZE`, the most its bitstream readers read past a packet's end. With
/// them a decoder can take the frame's bytes as they are instead of copying them into a padded
/// packet.
pub const FRAME_PADDING: usize = 64;

/// A completed frame's bytes, shared by reference count, followed by [`FRAME_PADDING`] zero bytes.
/// The bytes are written only while unshared (before the frame is handed out, and again once it
/// is recycled with no other holder), so the bytes and the padding stay as they are while any
/// reference lives.
#[derive(Clone, Debug)]
pub struct FrameBytes(Arc<Vec<u8>>);

impl Default for FrameBytes {
    fn default() -> Self {
        Self::seal(Arc::default())
    }
}

impl From<Vec<u8>> for FrameBytes {
    /// `bytes` with the padding after them, as a completed frame carries them.
    fn from(bytes: Vec<u8>) -> Self {
        Self::seal(Arc::new(bytes))
    }
}

impl FrameBytes {
    /// The unshared `storage`, with the padding written after its bytes. Storage that is shared
    /// after all (never the pool's) is copied rather than written.
    fn seal(mut storage: Arc<Vec<u8>>) -> Self {
        let bytes = Arc::make_mut(&mut storage);
        bytes.reserve(FRAME_PADDING);
        bytes.spare_capacity_mut()[..FRAME_PADDING].fill(std::mem::MaybeUninit::new(0));
        Self(storage)
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// The bytes and the [`FRAME_PADDING`] zero bytes after them.
    pub fn padded(&self) -> &[u8] {
        // SAFETY: `seal` reserved the padding past the length and initialised it, and the
        // vector is not written while this reference shares it.
        unsafe { std::slice::from_raw_parts(self.0.as_ptr(), self.0.len() + FRAME_PADDING) }
    }

    /// Whether this is the only reference to the bytes.
    pub fn unshared(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }

    /// A raw reference for C code to hold (a free callback's opaque pointer), given back with
    /// [`FrameBytes::from_raw`].
    pub fn into_raw(self) -> *const std::ffi::c_void {
        Arc::into_raw(self.0).cast()
    }

    /// The reference [`FrameBytes::into_raw`] made.
    ///
    /// # Safety
    /// `raw` came from `into_raw` and is given back once.
    pub unsafe fn from_raw(raw: *const std::ffi::c_void) -> Self {
        // SAFETY: caller guarantees `raw` came from `FrameBytes::into_raw` and is reclaimed once.
        Self(unsafe { Arc::from_raw(raw.cast()) })
    }

    /// The storage, emptied, for the next frame; None while another holder still has the bytes
    /// (they are freed when it lets go).
    fn reclaim(self) -> Option<Arc<Vec<u8>>> {
        let mut storage = self.0;
        Arc::get_mut(&mut storage)?.clear();
        Some(storage)
    }
}

/// `SS_FRAME_FEC_STATUS`, the FEC outcome of a frame block. Sunshine-derived hosts take it as
/// control message [`FEC_STATUS_TYPE`] (0x5502) to adapt their FEC; other hosts ignore it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FecStatus {
    pub frame_index: u32,
    pub highest_received_sequence: u16,
    pub next_contiguous_sequence: u16,
    pub missing_before_highest: u16,
    pub total_data_packets: u16,
    pub total_parity_packets: u16,
    pub received_data_packets: u16,
    pub received_parity_packets: u16,
    pub fec_percentage: u8,
    pub block_index: u8,
    pub block_count: u8,
}

impl FecStatus {
    /// The 21-byte big-endian control payload.
    pub fn to_bytes(&self) -> [u8; 21] {
        let mut out = [0; 21];
        out[0..4].copy_from_slice(&self.frame_index.to_be_bytes());
        let words = [
            self.highest_received_sequence,
            self.next_contiguous_sequence,
            self.missing_before_highest,
            self.total_data_packets,
            self.total_parity_packets,
            self.received_data_packets,
            self.received_parity_packets,
        ];
        for (i, word) in words.iter().enumerate() {
            out[4 + 2 * i..6 + 2 * i].copy_from_slice(&word.to_be_bytes());
        }
        out[18] = self.fec_percentage;
        out[19] = self.block_index;
        out[20] = self.block_count;
        out
    }
}

/// The FEC outcome of every finished frame block, for the once-a-second loss report (0x5539).
pub use rubylight_protocol::fec_report::FecBlock;

/// What the receiver tells the control stream, in the order the C core would act on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoSignal {
    /// `LiRequestIdrFrame`: request a key frame after a new failure.
    RequestIdr,
    /// The recovery timer fired without a new failure.
    RetryIdr,
    /// The decoder successfully decoded key frame `frame`: cancels any earlier deferred IDR
    /// request while keeping the outbound IDR rate-limit window intact.
    IdrDecoded { frame: u32 },
    /// `connectionDetectedFrameLoss`: invalidate these reference frames (RFI), or request a key
    /// frame when RFI is unavailable or the control stream's invalidation queue is full.
    InvalidateFrames { first: u32, last: u32 },
    /// `connectionSendFrameFecStatus`: queue a 0x5502 report (best effort, Sunshine hosts only).
    FecStatus(FecStatus),
    /// A frame block finished, recovered or not (Nightjar's FEC report, no C counterpart).
    FecBlock(FecBlock),
    /// `connectionReceivedCompleteFrame`: a frame completed; acknowledge it if it is an LTR
    /// frame and the host is Sunshine-derived with RFI enabled.
    FrameReceived { frame: u32, ltr: bool },
    /// `connectionSawFrame`: the first packet of a frame block arrived (connection quality).
    FrameSeen { frame: u32 },
    /// A batch of per-packet arrivals for the host's congestion control (0x5547), only after
    /// [`VideoReceiver::enable_transport_feedback`]. No C counterpart.
    TransportFeedback(rubylight_protocol::transport_feedback::TransportFeedback),
}

/// Receives the receiver's output. Calls happen inside [`VideoReceiver::receive`] and the
/// decoder feedback methods.
pub trait VideoSink {
    /// The first accepted packet of a block, before any early chunks or complete frame.
    /// Several blocks can belong to one frame. The timestamp is the raw 90 kHz RTP clock.
    fn incoming_frame(&mut self, _frame: u32, _rtp_timestamp: u32) {}
    /// Takes a completed frame, or hands it back when the decode queue is full. A full queue
    /// makes the receiver call [`VideoSink::flush_frames`], drop its state and request a key
    /// frame, as the C core does when its 15-frame queue overflows.
    fn frame(&mut self, frame: Frame) -> Result<(), Frame>;
    /// Discard every queued frame that has not reached the decoder, returning how many.
    fn flush_frames(&mut self) -> usize {
        0
    }
    fn signal(&mut self, signal: VideoSignal);
    /// One packet of the records envelope of the frame being assembled, in order, as soon as
    /// it is in the envelope (only with [`VideoConfig::early_chunks`]). `first` starts a new
    /// envelope, so everything given since the previous `first` is dropped. The `Frame` that
    /// ends the envelope carries `[0u32]` and then `[payload length][flags][payload]` for
    /// every chunk, so a sink that sees all chunks since `first` has seen the whole frame.
    fn chunk(&mut self, _first: bool, _flags: u32, _payload: &[u8]) {}
}

/// Receiver output as values, for callers that collect it.
#[derive(Debug)]
pub enum VideoEvent {
    Frame(Frame),
    Signal(VideoSignal),
    /// [`VideoSink::chunk`].
    Chunk {
        first: bool,
        flags: u32,
        payload: Vec<u8>,
    },
}

/// Collects everything and never reports a full queue.
impl VideoSink for Vec<VideoEvent> {
    fn frame(&mut self, frame: Frame) -> Result<(), Frame> {
        self.push(VideoEvent::Frame(frame));
        Ok(())
    }

    fn flush_frames(&mut self) -> usize {
        let before = self.len();
        self.retain(|event| !matches!(event, VideoEvent::Frame(_)));
        before - self.len()
    }

    fn signal(&mut self, signal: VideoSignal) {
        self.push(VideoEvent::Signal(signal));
    }

    fn chunk(&mut self, first: bool, flags: u32, payload: &[u8]) {
        self.push(VideoEvent::Chunk {
            first,
            flags,
            payload: payload.to_vec(),
        });
    }
}

/// Counters for the life of the receiver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoStats {
    /// Data packets in the FEC blocks started (`RTP_VIDEO_STATS.packetCountVideo`).
    pub packet_count_video: u32,
    /// Parity packets in the FEC blocks started (`RTP_VIDEO_STATS.packetCountFec`).
    pub packet_count_fec: u32,
    /// Datagrams received, including rejected ones.
    pub packets_received: u64,
    /// Data packets rebuilt from parity.
    pub packets_recovered: u64,
    /// Encrypted datagrams that failed authentication.
    pub decrypt_failures: u64,
    /// Frames handed to the sink.
    pub frames_completed: u64,
    /// Times the depacketizer dropped its frame state (each lost or skipped frame), except
    /// [`VideoStats::decoder_drops`]: network loss only.
    pub frame_drops: u64,
    /// Frames dropped because the decode queue overflowed: the overflowing frame, the queued
    /// frames flushed with it and every whole frame dropped while waiting for the key frame it
    /// requested. Local, not network loss; a frame lost or abandoned meanwhile stays in
    /// [`VideoStats::frame_drops`].
    pub decoder_drops: u64,
    /// The newest frame of which data arrived, 0 before the first. The step between two readings
    /// is how many frames the host sent in between: every frame of a gap, which
    /// [`VideoStats::frame_drops`] counts once.
    pub newest_frame: u32,
    /// Bytes and microseconds of the large frames ([`LARGE_FRAME_BYTES`]), from their first packet
    /// to their last: how fast the way here is, as far as the host's pacing asks it.
    pub large_frame_bytes: u64,
    pub large_frame_us: u64,
}

/// A frame of this size arrives over long enough a time to say how fast it came.
pub const LARGE_FRAME_BYTES: usize = 48 * 1024;

/// A packet waiting in the RTP queue. The buffer holds `packet_size + 16` bytes.
struct Packet {
    buf: Box<[u8]>,
    len: usize,
    seq: u16,
    receive_time_us: u64,
    presentation_time_us: u64,
    rtp_timestamp: u32,
    is_parity: bool,
}

impl Packet {
    fn data_offset(&self) -> usize {
        rtp_data_offset(self.buf[0])
    }
}

fn rtp_data_offset(header: u8) -> usize {
    if header & FLAG_EXTENSION != 0 { 16 } else { 12 }
}

const FLAG_EXTENSION: u8 = 0x10;
const FLAG_CONTAINS_PIC_DATA: u8 = 0x1;
const FLAG_EOF: u8 = 0x2;
const FLAG_SOF: u8 = 0x4;
const NV_VIDEO_PACKET_SIZE: usize = 16;

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn is_before16(x: u32, y: u32) -> bool {
    (x.wrapping_sub(y) & 0xFFFF) > 0x7FFF
}

fn is_before24(x: u32, y: u32) -> bool {
    (x.wrapping_sub(y) & 0xFF_FFFF) > 0x7F_FFFF
}

pub(crate) fn is_before32(x: u32, y: u32) -> bool {
    x.wrapping_sub(y) > 0x7FFF_FFFF
}

/// Recycled packet and frame buffers, so steady streaming does not allocate.
struct Pools {
    packet_size: usize,
    packets: Vec<Box<[u8]>>,
    /// Unshared, empty frame storage: an `Arc` that is reused too, so a frame allocates nothing.
    frames: Vec<(Arc<Vec<u8>>, Vec<FrameBuffer>)>,
}

const PACKET_POOL_LIMIT: usize = 4096;
/// Every frame the decode queue holds, plus the one being decoded: a decoder that falls
/// behind takes its frames back without allocating.
const FRAME_POOL_LIMIT: usize = crate::session::DECODE_UNIT_QUEUE_BOUND + 1;

impl Pools {
    fn packet(&mut self) -> Box<[u8]> {
        self.packets
            .pop()
            .unwrap_or_else(|| vec![0; self.packet_size + MAX_RTP_HEADER_SIZE].into_boxed_slice())
    }

    fn recycle_packet(&mut self, buf: Box<[u8]>) {
        if self.packets.len() < PACKET_POOL_LIMIT {
            self.packets.push(buf);
        }
    }

    /// Empty, unshared storage for a frame's bytes and buffers.
    fn frame_storage(&mut self) -> (Arc<Vec<u8>>, Vec<FrameBuffer>) {
        self.frames.pop().unwrap_or_default()
    }

    /// Takes a frame's storage back. Bytes a decoder still holds (FFmpeg keeping a packet past
    /// its call) stay its own until it lets go, and are freed then; their buffers list is kept.
    fn recycle_frame(&mut self, data: FrameBytes, mut buffers: Vec<FrameBuffer>) {
        if self.frames.len() < FRAME_POOL_LIMIT {
            buffers.clear();
            let storage = data.reclaim().unwrap_or_default();
            self.frames.push((storage, buffers));
        }
    }
}

/// Mutable state shared by the queue and the depacketizer during one call.
struct Io<'a, S: VideoSink> {
    sink: &'a mut S,
    pools: &'a mut Pools,
    stats: &'a mut VideoStats,
    now_us: u64,
}

/// Trailing frames still authenticated before dropping when `0x5547` arrival feedback is active,
/// so trailing FEC parity shards of just-completed frames are verified and tallied rather than
/// turning into false `NOT_RECEIVED` (`0xFFFF`) entries.
const ENCRYPTED_FEEDBACK_TRAILING_FRAMES: u32 = 16;

/// Pictures just behind the current one are late packets and trailing parity, never a sign that
/// the numbers went back. A stream only this far behind catches up by itself.
pub(crate) const LATE_PICTURES: u32 = 8;

/// A millisecond at 2.5 Gbps is about 222 normal packets, often several socket
/// reads. Bound the held burst by packet count and by 64 jumbo payloads.
const LOOKAHEAD_PACKETS: usize = 256;
const LOOKAHEAD_BYTES: usize = 64 * rubylight_protocol::video_packet::MAX_VIDEO_PACKET as usize;
const REORDER_GRACE_US: u64 = 1_000;

/// Per-stream GF(2^16) reassembly state when `x-rl-video.fecGf16:1` was negotiated.
#[derive(Default)]
struct Gf16Receive {
    assembler: crate::fec_gf16::Gf16FrameAssembler,
    frame_buf: Vec<u8>,
    current_frame: Option<u32>,
    first_receive_us: u64,
    rtp_timestamp: u32,
    extra_flags: u8,
    blocks_seen: u64,
    block_count: u8,
    data_shards: u32,
    parity_shards: u32,
    received_data_shards: u32,
    received_parity_shards: u32,
    arrived_shards: u32,
    fec_percentage: u8,
    highest_seq: u16,
    next_contiguous_seq: u16,
    missing_before_highest: u32,
    has_seq: bool,
    fast_seq_path: bool,
}

/// Only the live socket can lend an exclusive slot. Public receive calls keep
/// their input unchanged and packets queued for later always own a copy.
pub(crate) enum ReceiveDatagram<'a> {
    Shared(&'a [u8]),
    Slot(&'a mut [u8]),
}

impl AsRef<[u8]> for ReceiveDatagram<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Shared(bytes) => bytes,
            Self::Slot(bytes) => bytes,
        }
    }
}

/// The video receive path of one stream.
pub struct VideoReceiver {
    config: VideoConfig,
    queue: RtpQueue,
    depacketizer: Depacketizer,
    decryptor: Option<decrypt::Decryptor>,
    gf16: Option<Gf16Receive>,
    numbers: NumberCheck,
    /// Later packets that would retire an unfinished block or frame. Keep them in
    /// (frame, block) order, FIFO within each block. Tally only on arrival.
    lookahead: VecDeque<Packet>,
    lookahead_limit: usize,
    /// The front is the oldest unless an earlier block or timestamp arrived late.
    lookahead_by_time: bool,
    /// Cached minimum `receive_time_us` across `lookahead` when non-empty, invalidated to
    /// `None` only when popping an element equal to the cached minimum under out-of-order mode.
    lookahead_oldest: Option<u64>,
    pools: Pools,
    stats: VideoStats,
    /// Arrival feedback (0x5547) while the host takes it.
    feedback: Option<rubylight_protocol::transport_feedback::FeedbackTally>,
}

impl VideoReceiver {
    pub fn new(config: VideoConfig) -> Self {
        Self {
            queue: RtpQueue::new(&config),
            depacketizer: Depacketizer::new(&config),
            decryptor: config.encryption_key.as_ref().map(decrypt::Decryptor::new),
            gf16: None,
            numbers: NumberCheck::default(),
            lookahead: VecDeque::new(),
            lookahead_limit: (LOOKAHEAD_BYTES / config.packet_size.max(1)).min(LOOKAHEAD_PACKETS),
            lookahead_by_time: true,
            lookahead_oldest: None,
            pools: Pools {
                packet_size: config.packet_size,
                packets: Vec::new(),
                frames: Vec::new(),
            },
            stats: VideoStats::default(),
            feedback: None,
            config,
        }
    }

    /// Enables GF(2^16) Leopard-RS reassembly for a stream that negotiated `x-rl-video.fecGf16:1`.
    pub fn enable_gf16(&mut self) {
        let gf16 = self.gf16.get_or_insert_with(Gf16Receive::default);
        gf16.assembler
            .set_capture_timing(self.config.capture_timing);
        if self.config.pyrowave_records {
            gf16.assembler.set_pyrowave_records(usize::from(
                rubylight_protocol::video_packet::MAX_VIDEO_PACKET,
            ));
        }
        self.depacketizer.enable_gf16();
    }

    /// Switches encrypted video decryption from AES-128-GCM to ChaCha20-Poly1305 using the
    /// HKDF-derived 32-byte key negotiated via `x-rl-cipher.choice:2`.
    pub fn enable_chacha20(&mut self, key: [u8; 32]) {
        if self.config.encryption_key.is_some() {
            self.decryptor = Some(decrypt::Decryptor::new_chacha20(&key));
        }
    }

    /// Reports when each datagram arrived ([`VideoSignal::TransportFeedback`]), for a host that
    /// lists 0x5547 in `a=x-rl-control`.
    pub fn enable_transport_feedback(&mut self) {
        self.feedback.get_or_insert_with(Default::default);
    }

    pub fn config(&self) -> &VideoConfig {
        &self.config
    }

    /// Largest datagram the receiver reads; longer ones are truncated like a short `recv`.
    pub fn max_datagram_size(&self) -> usize {
        self.config.packet_size
            + MAX_RTP_HEADER_SIZE
            + if self.decryptor.is_some() {
                ENC_VIDEO_HEADER_SIZE
            } else {
                0
            }
    }

    /// Processes one datagram from the video socket received at `now_us` (any monotonic
    /// microsecond clock that also stamps completed frames). If the socket goes idle,
    /// call [`Self::expire_reorder`] at [`Self::reorder_deadline_us`].
    pub fn receive(&mut self, datagram: &[u8], now_us: u64, sink: &mut impl VideoSink) {
        self.receive_in_batch(datagram, now_us, true, sink);
    }

    /// One packet from a socket read. Check for speculative loss only after all the
    /// queued packets, including when a duplicate ends the read.
    pub(crate) fn receive_in_batch(
        &mut self,
        datagram: &[u8],
        now_us: u64,
        last: bool,
        sink: &mut impl VideoSink,
    ) {
        let mut packet = Some(ReceiveDatagram::Shared(datagram));
        while self.receive_step(packet.take(), now_us, last, false, sink) {}
    }

    /// The next deadline on the receive clock, if any. An idle desktop must still
    /// release a held recovery frame and report a persistent gap promptly.
    pub fn reorder_deadline_us(&self) -> Option<u64> {
        self.lookahead
            .front()
            .map(|first| self.oldest_arrival(first).saturating_add(REORDER_GRACE_US))
            .into_iter()
            .chain(self.queue.recovery_deadline_us())
            .min()
    }

    /// Process any outstanding reorder timeout when the socket goes idle.
    pub fn expire_reorder(&mut self, now_us: u64, sink: &mut impl VideoSink) {
        while self.receive_step(None, now_us, true, true, sink) {}
    }

    fn would_retire(&self, pkt: &[u8]) -> bool {
        if let Some(gf16) = &self.gf16
            && Self::is_gf16_packet(pkt)
        {
            return gf16.assembler.would_retire_frame(le32(pkt, 20));
        }
        self.queue.would_retire_block(pkt)
    }

    /// Old packets sort first for recycling, even at frame-number wrap. The
    /// GF16 assembler accepts all blocks of the same frame in arrival order.
    fn packet_order(packet: &Packet, current_frame: u32, is_gf16: bool) -> (i32, u8) {
        let pkt = &packet.buf[..packet.len];
        let (frame, block) = if is_gf16 && Self::is_gf16_packet(pkt) {
            (le32(pkt, 20), 0)
        } else {
            let offset = packet.data_offset();
            (le32(pkt, offset + 4), (pkt[offset + 11] >> 4) & 3)
        };
        (frame.wrapping_sub(current_frame) as i32, block)
    }

    fn push_lookahead(&mut self, packet: Packet) {
        let current = self.current_frame_number();
        let is_gf16 = self.gf16.is_some();
        let order = Self::packet_order(&packet, current, is_gf16);
        let arrival = packet.receive_time_us;
        // A whole burst from the next block just appends, without moving earlier packets.
        let key = |p: &Packet| Self::packet_order(p, current, is_gf16);
        if let Some(last) = self.lookahead.back() {
            if let Some(oldest) = self.lookahead_oldest.as_mut()
                && arrival < *oldest
            {
                *oldest = arrival;
            }
            if key(last) > order {
                self.lookahead_by_time = false;
                let pos = self.lookahead.partition_point(|p| key(p) <= order);
                self.lookahead.insert(pos, packet);
                return;
            }
            self.lookahead_by_time &= arrival >= last.receive_time_us;
        } else {
            self.lookahead_by_time = true;
            self.lookahead_oldest = Some(arrival);
        }
        self.lookahead.push_back(packet);
    }

    fn oldest_arrival(&self, first: &Packet) -> u64 {
        if self.lookahead_by_time {
            return first.receive_time_us;
        }
        if let Some(oldest) = self.lookahead_oldest {
            return oldest;
        }
        self.lookahead
            .iter()
            .map(|p| p.receive_time_us)
            .min()
            .expect("non-empty")
    }

    fn oldest_arrival_cached(&mut self, first_ts: u64) -> u64 {
        if self.lookahead_by_time {
            return first_ts;
        }
        if let Some(oldest) = self.lookahead_oldest {
            return oldest;
        }
        let oldest = self
            .lookahead
            .iter()
            .map(|p| p.receive_time_us)
            .min()
            .expect("non-empty");
        self.lookahead_oldest = Some(oldest);
        oldest
    }

    /// Pause at a frame boundary so the session can apply decoder feedback before
    /// processing another buffered frame. Resume with no datagram and the same clock.
    pub(crate) fn receive_step(
        &mut self,
        datagram: Option<ReceiveDatagram<'_>>,
        now_us: u64,
        last: bool,
        idle: bool,
        sink: &mut impl VideoSink,
    ) -> bool {
        let completed = self.stats.frames_completed;
        if let Some(datagram) = datagram {
            self.receive_packet(datagram, now_us, sink);
        }
        while let Some(packet) = self.lookahead.front() {
            if self.stats.frames_completed != completed {
                return true;
            }
            let first_ts = packet.receive_time_us;
            let should_hold = self.lookahead.len() < self.lookahead_limit
                && self.would_retire(&packet.buf[..packet.len]);
            if should_hold
                && (!last
                    || now_us.saturating_sub(self.oldest_arrival_cached(first_ts))
                        < REORDER_GRACE_US)
            {
                break;
            }
            let packet = self.lookahead.pop_front().expect("checked non-empty");
            if let Some(next_front) = self.lookahead.front() {
                if self.lookahead_by_time {
                    self.lookahead_oldest = Some(next_front.receive_time_us);
                } else if self.lookahead_oldest == Some(packet.receive_time_us) {
                    self.lookahead_oldest = None;
                }
            } else {
                self.lookahead_by_time = true;
                self.lookahead_oldest = None;
            }
            self.submit_packet(packet, now_us, sink);
        }
        // Give datagrams stamped exactly at the deadline priority over the timer.
        last && self.expire_gaps(now_us, REORDER_GRACE_US + u64::from(!idle), sink)
    }

    /// Whether a frame ended here: packets behind it no longer have to wait for it.
    fn expire_gaps(&mut self, now_us: u64, grace_us: u64, sink: &mut impl VideoSink) -> bool {
        let mut io = Io {
            sink,
            pools: &mut self.pools,
            stats: &mut self.stats,
            now_us,
        };
        if self
            .queue
            .finish_overdue_records(&mut self.depacketizer, &mut io, grace_us)
        {
            return true;
        }
        self.queue
            .predict_loss(&mut self.depacketizer, &mut io, grace_us);
        false
    }

    pub(crate) fn can_decrypt_in_slot(&self) -> bool {
        self.gf16.is_some() && self.decryptor.is_some()
    }

    fn receive_packet(
        &mut self,
        incoming: ReceiveDatagram<'_>,
        now_us: u64,
        sink: &mut impl VideoSink,
    ) {
        let datagram = incoming.as_ref();
        if rubylight_protocol::wifi_keepawake::is_datagram(datagram) {
            return;
        }
        self.stats.packets_received += 1;
        let datagram = &datagram[..datagram.len().min(self.max_datagram_size())];
        let header = if self.decryptor.is_some() {
            ENC_VIDEO_HEADER_SIZE
        } else {
            0
        };
        if datagram.len() < 12 + header {
            return;
        }
        // Unencrypted streams count every arrived datagram before queue filtering; encrypted
        // streams must authenticate first so forged UDP datagrams cannot move the feedback base.
        if self.decryptor.is_none() {
            if !self.belongs(datagram, now_us, sink) {
                return;
            }
            if let Some(tally) = self.feedback.as_mut() {
                let id = rubylight_protocol::transport_feedback::packet_id(datagram, false);
                if let Some(report) = id.and_then(|id| tally.packet(id, now_us)) {
                    sink.signal(VideoSignal::TransportFeedback(report));
                }
            }
            if self.gf16.is_some() && Self::is_gf16_packet(datagram) && !self.would_retire(datagram)
            {
                self.receive_gf16(datagram, now_us, now_us, sink);
                return;
            }
            if self.gf16.is_none() && self.queue.rejects_datagram(datagram) {
                return;
            }
        } else {
            // Encrypted streams drop stale/finished frames from the clear header before AEAD
            // decryption whenever arrival feedback does not need to authenticate and tally them.
            let clear_frame = le32(datagram, 12);
            if let Some(gf16) = self.gf16.as_ref() {
                if clear_frame != 0 {
                    let drop_pre_decrypt = if self.feedback.is_none() {
                        gf16.assembler.rejects_frame(clear_frame)
                    } else {
                        gf16.assembler.current_frame().is_some_and(|current| {
                            is_before32(clear_frame, current)
                                && current.wrapping_sub(clear_frame)
                                    > ENCRYPTED_FEEDBACK_TRAILING_FRAMES
                        })
                    };
                    if drop_pre_decrypt {
                        return;
                    }
                }
            } else if clear_frame != 0
                && is_before32(clear_frame, self.queue.current_frame_number())
                && (self.feedback.is_none()
                    || self.queue.current_frame_number().wrapping_sub(clear_frame)
                        > ENCRYPTED_FEEDBACK_TRAILING_FRAMES)
            {
                return;
            }
        }
        let wire_len = datagram.len();
        let len = wire_len - header;
        let mut pooled = None;
        let in_slot = matches!(incoming, ReceiveDatagram::Slot(_));
        let (prefix, plain) = match incoming {
            ReceiveDatagram::Slot(slot) => {
                let (prefix, body) = slot[..wire_len].split_at_mut(header);
                (&*prefix, body)
            }
            ReceiveDatagram::Shared(bytes) => {
                let (prefix, body) = bytes[..wire_len].split_at(header);
                let plain = &mut pooled.insert(self.pools.packet())[..len];
                plain.copy_from_slice(body);
                (prefix, plain)
            }
        };
        if let Some(decryptor) = &self.decryptor {
            let accepted = if decryptor.open(prefix, plain).is_some() {
                if let Some(tally) = self.feedback.as_mut() {
                    let id = rubylight_protocol::transport_feedback::packet_id(prefix, true);
                    if let Some(report) = id.and_then(|id| tally.packet(id, now_us)) {
                        sink.signal(VideoSignal::TransportFeedback(report));
                    }
                }
                // Only the authenticated RTP frame may reject a packet after tallying.
                let off = rtp_data_offset(plain[0]) + 4;
                let auth_frame = if len >= off + 4 { le32(plain, off) } else { 0 };
                auth_frame == 0
                    || !match self.gf16.as_ref() {
                        Some(gf16) => gf16.assembler.rejects_frame(auth_frame),
                        None => is_before32(auth_frame, self.queue.current_frame_number()),
                    }
            } else {
                self.stats.decrypt_failures += 1;
                false
            };
            if !accepted {
                if let Some(buf) = pooled {
                    self.pools.recycle_packet(buf);
                }
                return;
            }
        }
        let buf = if in_slot {
            if self.gf16.is_some() && Self::is_gf16_packet(plain) && !self.would_retire(plain) {
                self.receive_gf16(plain, now_us, now_us, sink);
                return;
            }
            // Lookahead and the GF8 queue outlive this receive, even on a GF16 stream.
            let mut buf = self.pools.packet();
            buf[..len].copy_from_slice(plain);
            buf
        } else {
            pooled.expect("shared datagram was copied into a packet buffer")
        };
        let packet = Packet {
            seq: u16::from_be_bytes([buf[2], buf[3]]),
            rtp_timestamp: u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
            buf,
            len,
            receive_time_us: now_us,
            presentation_time_us: 0,
            is_parity: false,
        };
        if self.would_retire(&packet.buf[..len]) {
            self.push_lookahead(packet);
        } else {
            self.submit_packet(packet, now_us, sink);
        }
    }

    /// Whether a plain packet can belong to the stream by its framing and picture number. Starts
    /// over first when the stream turns out to be somewhere else.
    #[inline(always)]
    fn belongs(&mut self, pkt: &[u8], now_us: u64, sink: &mut impl VideoSink) -> bool {
        let gf16 = self
            .gf16
            .as_ref()
            .map(|gf16| gf16.assembler.current_frame());
        let (frame, current) = if let Some(current) = gf16
            && Self::is_gf16_packet(pkt)
        {
            let Some(current) = current else {
                // Parity in the other framing can carry the flag by chance, but no valid header.
                if self.stats.newest_frame != 0
                    && rubylight_protocol::fec_gf16::parse_packet(pkt).is_some()
                {
                    // What came before in the other framing says nothing about this one.
                    self.restart_at(le32(pkt, 20), pkt, now_us, sink);
                }
                return true;
            };
            (le32(pkt, 20), current)
        } else {
            // A host may send a placeholder in the other framing, but only ahead of the video.
            if gf16.flatten().is_some() {
                return false;
            }
            let offset = rtp_data_offset(pkt[0]);
            if pkt.len() < offset + NV_VIDEO_PACKET_SIZE {
                return true;
            }
            (le32(pkt, offset + 4), self.queue.current_frame_number())
        };
        numbers::expected(frame, current) || self.judge_number(pkt, frame, current, now_us, sink)
    }

    #[cold]
    fn judge_number(
        &mut self,
        pkt: &[u8],
        frame: u32,
        current: u32,
        now_us: u64,
        sink: &mut impl VideoSink,
    ) -> bool {
        let ((since_us, packets), starts) = match &self.gf16 {
            Some(gf16) if Self::is_gf16_packet(pkt) => (
                (gf16.first_receive_us, gf16.arrived_shards),
                rubylight_protocol::fec_gf16::parse_packet(pkt)
                    .is_some_and(|(h, _)| h.block_index == 0 && h.shard_index == 0),
            ),
            _ => (self.queue.progress(), RtpQueue::starts_picture(pkt)),
        };
        let progress = Progress {
            newest: self.stats.newest_frame,
            since_us,
            packets,
        };
        match self.numbers.judge(frame, current, starts, progress, now_us) {
            Verdict::Take => true,
            Verdict::Drop => false,
            Verdict::Restart => {
                self.restart_at(frame, pkt, now_us, sink);
                true
            }
        }
    }

    /// Goes on at picture `frame`, which `pkt` begins, whatever was received so far.
    fn restart_at(&mut self, frame: u32, pkt: &[u8], now_us: u64, sink: &mut impl VideoSink) {
        for packet in self.lookahead.drain(..) {
            self.pools.recycle_packet(packet.buf);
        }
        self.lookahead_by_time = true;
        self.lookahead_oldest = None;
        if let Some(gf16) = self.gf16.as_mut()
            && Self::is_gf16_packet(pkt)
        {
            gf16.assembler.restart_at(frame);
            gf16.current_frame = gf16.assembler.current_frame();
        }
        let mut io = Io {
            sink,
            pools: &mut self.pools,
            stats: &mut self.stats,
            now_us,
        };
        // Ahead of the key frame request, which refers to the newest picture seen.
        io.sink.signal(VideoSignal::FrameSeen { frame });
        self.queue
            .restart_at(frame, &mut self.depacketizer, &mut io);
        let index = le32(pkt, rtp_data_offset(pkt[0])) >> 8;
        self.depacketizer.restart_at(frame, index, &mut io);
    }

    fn submit_packet(&mut self, packet: Packet, now_us: u64, sink: &mut impl VideoSink) {
        let pkt = &packet.buf[..packet.len];
        if self.gf16.is_some() && Self::is_gf16_packet(pkt) {
            self.receive_gf16(pkt, packet.receive_time_us, now_us, sink);
            self.pools.recycle_packet(packet.buf);
            return;
        }
        let mut io = Io {
            sink,
            pools: &mut self.pools,
            stats: &mut self.stats,
            now_us,
        };
        if let Err(packet) = self
            .queue
            .add_packet(packet, &mut self.depacketizer, &mut io)
        {
            io.pools.recycle_packet(packet.buf);
        }
    }

    fn is_gf16_packet(pkt: &[u8]) -> bool {
        pkt.len() > rubylight_protocol::fec_gf16::MULTI_FEC_FLAGS_OFFSET
            && pkt[rubylight_protocol::fec_gf16::MULTI_FEC_FLAGS_OFFSET]
                & rubylight_protocol::fec_gf16::MULTI_FEC_FLAG_GF16
                != 0
    }

    #[allow(clippy::too_many_arguments)]
    fn build_gf16_fec_status(
        frame_index: u32,
        mut data_shards: u32,
        parity_shards: u32,
        mut received_data: u32,
        mut received_parity: u32,
        blocks_seen: u64,
        block_count: u8,
        missing_before_highest: u32,
        highest_seq: u16,
        next_contiguous_seq: u16,
        fec_percentage: u8,
        recovered: usize,
        unrecovered: bool,
    ) -> FecStatus {
        if unrecovered {
            let seen_blocks = blocks_seen.count_ones();
            let total_blocks = u32::from(block_count.max(1));
            if seen_blocks < total_blocks {
                let unseen = total_blocks - seen_blocks;
                let avg_block_data = (data_shards / seen_blocks.max(1)).max(1);
                data_shards = data_shards.saturating_add(unseen.saturating_mul(avg_block_data));
            }
        }
        let total_data = data_shards.clamp(1, u32::from(u16::MAX));
        let total_parity = parity_shards.min(u32::from(u16::MAX));
        if data_shards > u32::from(u16::MAX) {
            received_data = ((u64::from(received_data) * u64::from(total_data))
                / u64::from(data_shards)) as u32;
            if parity_shards > u32::from(u16::MAX) {
                received_parity = ((u64::from(received_parity) * u64::from(total_parity))
                    / u64::from(parity_shards)) as u32;
            }
        }
        received_data = received_data.min(total_data);
        received_parity = received_parity.min(total_parity);
        if unrecovered && received_data.saturating_add(received_parity) >= total_data {
            let max_received = total_data - 1;
            if received_data > max_received {
                received_data = max_received;
                received_parity = 0;
            } else {
                received_parity = max_received - received_data;
            }
        } else if recovered > 0 {
            if received_data >= total_data {
                received_data = total_data - 1;
            }
            if received_data.saturating_add(received_parity) < total_data {
                let need = total_data - received_data;
                received_parity = need.min(total_parity);
                if received_data.saturating_add(received_parity) < total_data {
                    received_data = total_data - received_parity;
                }
            }
        }
        let total = total_data + total_parity;
        let received = received_data + received_parity;
        let mut missing = missing_before_highest;
        if recovered > 0 && missing == 0 {
            missing = total_data - received_data;
        }
        let missing = missing
            .min(total.saturating_sub(received))
            .min(u32::from(u16::MAX)) as u16;
        let max_span = total.min(u32::from(u16::MAX));
        let span = u32::from(
            highest_seq
                .wrapping_add(1)
                .wrapping_sub(next_contiguous_seq),
        );
        let next_contiguous = if span <= max_span {
            next_contiguous_seq
        } else {
            highest_seq.wrapping_add(1).wrapping_sub(max_span as u16)
        };
        FecStatus {
            frame_index,
            highest_received_sequence: highest_seq,
            next_contiguous_sequence: next_contiguous,
            missing_before_highest: missing,
            total_data_packets: total_data as u16,
            total_parity_packets: total_parity as u16,
            received_data_packets: received_data as u16,
            received_parity_packets: received_parity as u16,
            fec_percentage,
            block_index: 0,
            block_count: 1,
        }
    }

    fn receive_gf16(
        &mut self,
        pkt: &[u8],
        arrival_us: u64,
        now_us: u64,
        sink: &mut impl VideoSink,
    ) {
        let Some(gf16) = self.gf16.as_mut() else {
            return;
        };
        let prev_frame = gf16.current_frame;
        let prev_dropped = gf16.assembler.frames_dropped;
        let mut parsed_header = None;
        // Validate and ingest the shard BEFORE mutating `Gf16Receive` metadata so a malformed
        // or bogus-frame packet cannot poison `current_frame`, timestamps, or `extra_flags`.
        let pushed = gf16
            .assembler
            .push_with_header(pkt, &mut gf16.frame_buf, &mut parsed_header);
        let assembler_frame = gf16.assembler.current_frame();
        if pushed.is_err() && assembler_frame == prev_frame {
            return;
        }
        let mut io = Io {
            sink,
            pools: &mut self.pools,
            stats: &mut self.stats,
            now_us,
        };
        let frame_index = le32(pkt, 20);
        if assembler_frame == Some(frame_index)
            && prev_frame.is_none_or(|cur| is_before32(cur, frame_index))
        {
            // Only the assembler has advanced. The counters still describe the old frame.
            if gf16.assembler.frames_dropped > prev_dropped {
                if let Some(dropped_frame) = prev_frame {
                    if gf16.data_shards > 0 {
                        io.sink
                            .signal(VideoSignal::FecStatus(Self::build_gf16_fec_status(
                                dropped_frame,
                                gf16.data_shards,
                                gf16.parity_shards,
                                gf16.received_data_shards,
                                gf16.received_parity_shards,
                                gf16.blocks_seen,
                                gf16.block_count,
                                gf16.missing_before_highest,
                                gf16.highest_seq,
                                gf16.next_contiguous_seq,
                                gf16.fec_percentage,
                                0,
                                true,
                            )));
                    }
                    let total = gf16.data_shards.saturating_add(gf16.parity_shards);
                    io.sink.signal(VideoSignal::FecBlock(FecBlock {
                        frame: dropped_frame,
                        block_index: 0,
                        block_count: 1,
                        data_shards: gf16.data_shards,
                        parity_shards: gf16.parity_shards,
                        arrived_shards: gf16.arrived_shards,
                        missing_shards: total.saturating_sub(gf16.arrived_shards),
                        unrecovered: true,
                    }));
                    self.depacketizer.notify_frame_lost(
                        frame_index.wrapping_sub(1),
                        false,
                        &mut io,
                    );
                }
            } else if let Some(prev) = prev_frame
                && frame_index != prev.wrapping_add(1)
            {
                self.depacketizer
                    .notify_frame_lost(frame_index.wrapping_sub(1), false, &mut io);
            }
            gf16.current_frame = Some(frame_index);
            gf16.first_receive_us = arrival_us;
            gf16.rtp_timestamp = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
            gf16.extra_flags = 0;
            gf16.blocks_seen = 0;
            gf16.block_count = parsed_header.map_or(1, |h| h.block_count);
            gf16.data_shards = 0;
            gf16.parity_shards = 0;
            gf16.received_data_shards = 0;
            gf16.received_parity_shards = 0;
            gf16.arrived_shards = 0;
            gf16.fec_percentage = ((le32(pkt, 28) >> 4) & 0xFF) as u8;
            gf16.highest_seq = 0;
            gf16.next_contiguous_seq = 0;
            gf16.missing_before_highest = 0;
            gf16.has_seq = false;
            gf16.fast_seq_path = false;
            io.stats.newest_frame = frame_index;
            if pushed.is_ok() {
                io.sink.incoming_frame(frame_index, gf16.rtp_timestamp);
            }
            io.sink
                .signal(VideoSignal::FrameSeen { frame: frame_index });
        }
        if gf16.current_frame == Some(frame_index) {
            let (data_shards, parity_shards, recv_data, recv_parity) =
                gf16.assembler.shard_counts();
            let arrived = recv_data.saturating_add(recv_parity);
            if arrived > gf16.arrived_shards {
                gf16.extra_flags |= pkt[25];
                gf16.data_shards = data_shards;
                gf16.parity_shards = parity_shards;
                gf16.received_data_shards = recv_data;
                gf16.received_parity_shards = recv_parity;
                gf16.arrived_shards = arrived;
                if let Some(header) = parsed_header {
                    let bit = 1u64.checked_shl(u32::from(header.block_index)).unwrap_or(0);
                    if bit != 0 && gf16.blocks_seen & bit == 0 {
                        gf16.blocks_seen |= bit;
                        io.stats.packet_count_video = io
                            .stats
                            .packet_count_video
                            .wrapping_add(u32::from(header.data_shards));
                        io.stats.packet_count_fec = io
                            .stats
                            .packet_count_fec
                            .wrapping_add(u32::from(header.parity_shards));
                    }
                }
                let seq = u16::from_be_bytes([pkt[2], pkt[3]]);
                if !gf16.has_seq {
                    let shard_offset = parsed_header.map_or(0, |h| h.shard_index);
                    let block_lowest = seq.wrapping_sub(shard_offset);
                    gf16.highest_seq = seq;
                    if parsed_header.is_some_and(|h| h.block_index == 0) {
                        gf16.next_contiguous_seq = if shard_offset == 0 {
                            seq.wrapping_add(1)
                        } else {
                            block_lowest
                        };
                        gf16.fast_seq_path = shard_offset == 0;
                    } else {
                        gf16.next_contiguous_seq = block_lowest;
                        gf16.fast_seq_path = false;
                    }
                    gf16.missing_before_highest = u32::from(shard_offset);
                    gf16.has_seq = true;
                } else if gf16.fast_seq_path && seq == gf16.next_contiguous_seq {
                    gf16.next_contiguous_seq = seq.wrapping_add(1);
                    gf16.highest_seq = seq;
                } else {
                    gf16.fast_seq_path = false;
                    if is_before16(gf16.highest_seq.into(), seq.into()) {
                        let gap = u32::from(seq.wrapping_sub(gf16.highest_seq).wrapping_sub(1));
                        gf16.missing_before_highest =
                            gf16.missing_before_highest.saturating_add(gap);
                        gf16.highest_seq = seq;
                    } else {
                        gf16.missing_before_highest = gf16.missing_before_highest.saturating_sub(1);
                    }
                }
            }
        }
        if let Ok(Some(mut gf_frame)) = pushed {
            io.stats.packets_recovered += gf_frame.recovered as u64;
            if (gf_frame.recovered > 0 || gf16.missing_before_highest > 0) && gf16.data_shards > 0 {
                io.sink
                    .signal(VideoSignal::FecStatus(Self::build_gf16_fec_status(
                        gf_frame.frame_index,
                        gf16.data_shards,
                        gf16.parity_shards,
                        gf16.received_data_shards,
                        gf16.received_parity_shards,
                        gf16.blocks_seen,
                        gf16.block_count,
                        gf16.missing_before_highest,
                        gf16.highest_seq,
                        gf16.next_contiguous_seq,
                        gf16.fec_percentage,
                        gf_frame.recovered,
                        false,
                    )));
            }
            io.sink.signal(VideoSignal::FecBlock(FecBlock {
                frame: gf_frame.frame_index,
                block_index: 0,
                block_count: 1,
                data_shards: gf16.data_shards,
                parity_shards: gf16.parity_shards,
                arrived_shards: gf16.arrived_shards,
                missing_shards: gf_frame.recovered as u32,
                unrecovered: false,
            }));
            self.depacketizer.process_gf16_frame_with_envelope(
                &mut gf_frame,
                gf16.extra_flags,
                gf16.first_receive_us,
                gf16.rtp_timestamp,
                gf16.assembler.last_frame_enveloped(),
                &mut io,
            );
            gf16.frame_buf = gf_frame.data;
            gf16.frame_buf.clear();
        }
    }

    /// The decoder accepted a frame (`DR_OK`). A decoded key frame enables RFI recovery.
    pub fn frame_decoded(&mut self, frame_type: FrameType) {
        if frame_type == FrameType::Idr {
            self.depacketizer.idr_frame_processed();
        }
    }

    /// Whether [`frame_decoded`](Self::frame_decoded) has been told of a key frame.
    #[cfg(test)]
    pub(crate) fn idr_decoded(&self) -> bool {
        self.depacketizer.idr_decoded()
    }

    /// The decoder needs a key frame (`DR_NEED_IDR`, `requestDecoderRefresh`): flushes the
    /// sink's queued frames, drops the frame in progress at its end and requests a key frame.
    pub fn request_decoder_refresh(&mut self, sink: &mut impl VideoSink) {
        self.depacketizer.request_decoder_refresh(sink);
    }

    /// From now on every loss waits for a key frame and asks for one, as without RFI: the
    /// decoder that negotiated RFI was replaced by one that never asked for it.
    pub fn recover_with_idr_only(&mut self) {
        self.depacketizer.require_idr();
        self.queue.rfi = false;
    }

    /// Whether losses still recover with reference frame invalidation (`recover_with_idr_only`).
    #[cfg(test)]
    pub(crate) fn rfi_recovery(&self) -> bool {
        self.queue.rfi
    }

    /// The host display's HDR mode from the control stream; frames report it and use BT.2020
    /// while it is on.
    pub fn set_hdr_active(&mut self, active: bool) {
        self.depacketizer.hdr_active = active;
    }

    /// The frame the RTP queue (or GF(2^16) assembler) is assembling.
    pub fn current_frame_number(&self) -> u32 {
        self.gf16
            .as_ref()
            .and_then(|g| g.current_frame)
            .unwrap_or_else(|| self.queue.current_frame_number())
    }

    /// The first lost/unconfirmed frame number recorded when `stats.frame_drops` last incremented.
    /// Every intact frame already handed to the decode queue before that loss is strictly before
    /// this number (under [`is_before32`]).
    pub(crate) fn last_drop_boundary(&self) -> Option<u32> {
        self.depacketizer.last_drop_boundary()
    }

    pub(crate) fn first_skipped(&self) -> Option<u32> {
        self.depacketizer.first_skipped
    }

    pub fn stats(&self) -> VideoStats {
        self.stats
    }

    /// [`VideoStats::decoder_drops`] alone, for the caller that publishes only it.
    pub fn decoder_drops(&self) -> u64 {
        self.stats.decoder_drops
    }

    /// Returns a frame's buffers once the caller is done with it, to be reused.
    pub fn recycle(&mut self, frame: Frame) {
        self.pools.recycle_frame(frame.data, frame.buffers);
    }
}

#[cfg(test)]
pub(crate) mod tests;
