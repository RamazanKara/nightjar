//! Completed video, early chunks, loss feedback and counters shared by stream receivers.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from packet reception on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

use std::ops::Range;
use std::sync::Arc;

pub use crate::stream_settings::{
    VIDEO_FORMAT_MASK_AV1, VIDEO_FORMAT_MASK_H264, VIDEO_FORMAT_MASK_H265, VIDEO_FORMAT_MASK_PYROWAVE,
};

pub const COLORSPACE_REC_601: u8 = crate::stream_settings::COLORSPACE_REC_601 as u8;
pub const COLORSPACE_REC_709: u8 = crate::stream_settings::COLORSPACE_REC_709 as u8;
pub const COLORSPACE_REC_2020: u8 = crate::stream_settings::COLORSPACE_REC_2020 as u8;

#[doc(hidden)]
#[inline]
pub fn is_before32(x: u32, y: u32) -> bool {
    x.wrapping_sub(y) > 0x7FFF_FFFF
}

/// Pictures just behind the current one are late packets and trailing parity, never a sign that
/// the numbers went back. A stream only this far behind catches up by itself.
#[doc(hidden)]
pub const LATE_PICTURES: u32 = 8;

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
    /// Presentation time in microseconds.
    pub presentation_time_us: u64,
    /// The stream clock in 90 kHz units. The public field keeps its original name.
    pub rtp_timestamp: u32,
    /// Host capture-start timestamp in microseconds (on the host's capture-clock domain) when
    /// negotiated capture timing is active; 0 when unavailable.
    pub capture_start_host_us: u64,
    pub hdr_active: bool,
    pub colorspace: u8,
    #[doc(hidden)]
    pub data: FrameBytes,
    #[doc(hidden)]
    pub buffers: Vec<FrameBuffer>,
}

impl Frame {
    /// All buffers back to back.
    #[inline]
    pub fn data(&self) -> &[u8] {
        self.data.as_slice()
    }

    /// The frame's bytes as a reference a decoder can keep past the call that submits the frame
    /// (FFmpeg's reference-counted packets), with [`FRAME_PADDING`] zero bytes after them. Bytes
    /// still held when the frame is recycled are not reused: they are freed when the last holder
    /// lets go, and the pool makes up for them.
    #[inline]
    pub fn shared_data(&self) -> FrameBytes {
        self.data.clone()
    }

    #[inline]
    pub fn buffers(&self) -> &[FrameBuffer] {
        &self.buffers
    }

    /// Each buffer's type and bytes, in order.
    #[inline]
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
    #[doc(hidden)]
    #[inline]
    pub fn seal(mut storage: Arc<Vec<u8>>) -> Self {
        let bytes = Arc::make_mut(&mut storage);
        bytes.reserve(FRAME_PADDING);
        bytes.spare_capacity_mut()[..FRAME_PADDING].fill(std::mem::MaybeUninit::new(0));
        Self(storage)
    }

    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// The bytes and the [`FRAME_PADDING`] zero bytes after them.
    #[inline]
    pub fn padded(&self) -> &[u8] {
        // SAFETY: `seal` reserved the padding past the length and initialised it, and the
        // vector is not written while this reference shares it.
        unsafe { std::slice::from_raw_parts(self.0.as_ptr(), self.0.len() + FRAME_PADDING) }
    }

    /// Whether this is the only reference to the bytes.
    #[inline]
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
    #[doc(hidden)]
    #[inline]
    pub fn reclaim(self) -> Option<Arc<Vec<u8>>> {
        let mut storage = self.0;
        Arc::get_mut(&mut storage)?.clear();
        Some(storage)
    }
}

/// The FEC outcome of a frame block, for hosts that adapt their redundancy.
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
    /// transport feedback was enabled. No C counterpart.
    TransportFeedback(rubylight_protocol::transport_feedback::TransportFeedback),
}

/// Output of the receive loop and decoder feedback methods.
pub trait VideoSink {
    /// The first accepted packet of a block, before any early chunks or complete frame.
    /// Several blocks can belong to one frame. The timestamp is the 90 kHz stream clock.
    fn incoming_frame(&mut self, _frame: u32, _timestamp_90khz: u32) {}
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
    /// it is in the envelope when early delivery was negotiated. `first` starts a new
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
    /// Data packets in the FEC blocks started.
    pub packet_count_video: u32,
    /// Parity packets in the FEC blocks started.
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
