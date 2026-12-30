//! nightjar-core's decoder and audio renderer, forwarded to MoonBridge's `bridgeDr*` and
//! `bridgeAr*` callbacks as `callbacks.c` does (moonlight-common-c's Android binding, GPL-3.0,
//! Cameron Gutman and contributors): parameter sets are submitted on their own, picture data
//! in one buffer, and Opus is decoded here so Java receives PCM. Passthrough PCM goes on as
//! shorts the same way; AC3 and E-AC3 frames go to `bridgeArPlayEncoded` as bytes.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};

use jni::objects::{GlobalRef, JShortArray};

use nightjar_core::sdp::VIDEO_FORMAT_MASK_PYROWAVE;
use nightjar_core::session::{
    self, AudioGauges, AudioRenderer, AudioSetup, ChunkBatch, DecodeStatus, VideoChunk,
    VideoDecoder, VideoSetup,
};
use nightjar_core::video::{BufferType, Frame, FrameBuffer};
use rubylight_protocol::pyrowave::PACKET_FRAME_END;

use crate::bridge::{self, Bridge, byte_array};
use crate::extras::audio_configuration_to_int;
use crate::{opus, platform};

const DR_OK: i32 = 0;
const BUFFER_TYPE_PICDATA: i32 = 0;

static AUDIO_CODEC: AtomicU32 = AtomicU32::new(0);
static AUDIO_CHANNELS: AtomicU32 = AtomicU32::new(0);
static AUDIO_SAMPLE_RATE: AtomicU32 = AtomicU32::new(0);
static AUDIO_BIT_DEPTH: AtomicU32 = AtomicU32::new(0);
static AUDIO_BYTES: AtomicU64 = AtomicU64::new(0);

/// Returns `[codec, channels, sample_rate_hz, bit_depth, wire_bytes]` for the active audio stream.
pub fn audio_stream_stats() -> [i64; 5] {
    [
        i64::from(AUDIO_CODEC.load(Ordering::Relaxed)),
        i64::from(AUDIO_CHANNELS.load(Ordering::Relaxed)),
        i64::from(AUDIO_SAMPLE_RATE.load(Ordering::Relaxed)),
        i64::from(AUDIO_BIT_DEPTH.load(Ordering::Relaxed)),
        AUDIO_BYTES.load(Ordering::Relaxed).min(i64::MAX as u64) as i64,
    ]
}

/// Resets active audio stream telemetry counters on cleanup or stream teardown.
pub fn reset_audio_stream_stats() {
    AUDIO_CODEC.store(0, Ordering::Relaxed);
    AUDIO_CHANNELS.store(0, Ordering::Relaxed);
    AUDIO_SAMPLE_RATE.store(0, Ordering::Relaxed);
    AUDIO_BIT_DEPTH.store(0, Ordering::Relaxed);
    AUDIO_BYTES.store(0, Ordering::Relaxed);
}

fn resolved_audio_sample_rate(setup: &AudioSetup) -> u32 {
    use rubylight_protocol::audio_ext::CODEC_PCM;
    if setup.codec == CODEC_PCM
        && let Some(fmt) = setup.pcm_format
        && fmt.rate_hz > 0
    {
        fmt.rate_hz
    } else if setup.opus.sample_rate > 0 {
        setup.opus.sample_rate
    } else {
        48_000
    }
}

fn record_audio_setup(setup: &AudioSetup) {
    use rubylight_protocol::audio_ext::{CODEC_OPUS, CODEC_PCM};
    let channels = if setup.codec == CODEC_OPUS && setup.opus.channel_count > 0 {
        u32::from(setup.opus.channel_count)
    } else {
        u32::from(setup.configuration.channel_count)
    };
    let sample_rate = resolved_audio_sample_rate(setup);
    let bit_depth = match setup.codec {
        CODEC_PCM => setup.pcm_format.map_or(16, |fmt| u32::from(fmt.bits)),
        CODEC_OPUS => 16,
        _ => 0,
    };
    AUDIO_BYTES.store(0, Ordering::Relaxed);
    AUDIO_CODEC.store(u32::from(setup.codec), Ordering::Relaxed);
    AUDIO_CHANNELS.store(channels, Ordering::Relaxed);
    AUDIO_SAMPLE_RATE.store(sample_rate, Ordering::Relaxed);
    AUDIO_BIT_DEPTH.store(bit_depth, Ordering::Relaxed);
}

pub struct Video {
    bridge: Arc<Bridge>,
    buffer: Option<GlobalRef>,
    capacity: usize,
    /// PyroWave records frames reach the renderer as their packets arrive (early record push).
    early: bool,
    /// Picture data goes to Java in place, as a direct buffer or raw pointer ([`direct_hand_off`]).
    direct: bool,
    /// The negotiated stream is PyroWave, which reads raw native pointers directly in C++.
    pyrowave: bool,
    /// The "Video data straight to the decoder" setting, for [`direct_hand_off`].
    codec_direct: bool,
    chunks: ChunkScratch,
    /// A frame went to the decoder: the launch curtain has heard of the first picture.
    pictured: bool,
}

impl Video {
    pub fn new(bridge: Arc<Bridge>, early: bool, codec_direct: bool) -> Self {
        Self {
            bridge,
            buffer: None,
            capacity: 0,
            early,
            direct: false,
            pyrowave: false,
            codec_direct,
            chunks: ChunkScratch::default(),
            pictured: false,
        }
    }

    /// Hands the collected chunks to `bridgeDrSubmitChunks`: Java's renderer copies them out
    /// before it returns, and the frame comes after them on this thread.
    fn flush_chunks(&mut self) {
        if self.chunks.bytes.is_empty() {
            return;
        }
        let Self {
            bridge,
            buffer,
            capacity,
            direct,
            pyrowave,
            chunks,
            ..
        } = self;
        let first = chunks.first;
        flush_bytes(
            bridge,
            buffer,
            capacity,
            *direct,
            *pyrowave,
            &chunks.bytes,
            first,
        );
        chunks.clear();
    }
}

/// Sends one batch of records-envelope bytes to Java. With `direct`, the bytes are handed over
/// in place as a direct buffer (or raw native pointer for PyroWave) and only read during the
/// call; otherwise they are copied into the reusable Java `byte[]`. The caller keeps `bytes`
/// alive across the whole synchronous JNI call.
fn flush_bytes(
    bridge: &Bridge,
    buffer: &mut Option<GlobalRef>,
    capacity: &mut usize,
    direct: bool,
    pyrowave: bool,
    bytes: &[u8],
    first: bool,
) {
    if bytes.is_empty() {
        return;
    }
    if direct {
        flush_bytes_in_place(bridge, pyrowave, bytes, first);
        return;
    }
    let needed = bytes.len();
    bridge.with_env(|env| {
        if needed > *capacity || buffer.is_none() {
            let size = grown_capacity(needed, *capacity);
            let array = env.new_byte_array(size as i32)?;
            *buffer = Some(env.new_global_ref(array)?);
            *capacity = size;
        }
        let buffer = buffer.as_ref().expect("allocated above");
        env.set_byte_array_region(byte_array(buffer), 0, bridge::jbytes(bytes))?;
        let args = [
            bridge::object(buffer.as_obj()),
            bridge::int(needed as i32),
            jni::objects::JValue::Bool(first.into()).as_jni(),
        ];
        bridge.void(env, bridge.m.dr_chunks, &args);
        Ok(())
    });
}

/// The direct path of [`flush_bytes`]: Java's renderer reads the bytes during the synchronous
/// call only, so no pointer outlives this function.
fn flush_bytes_in_place(bridge: &Bridge, pyrowave: bool, bytes: &[u8], first: bool) {
    let length = bytes.len();
    if pyrowave {
        // Primitive-only JNI call: allocates zero local refs, skipping Push/PopLocalFrame.
        // SAFETY: Native PyroWave reads `bytes` synchronously during this call only;
        // the caller does not move or clear the backing memory until after the call returns.
        bridge.with_attached(|env| {
            let args = [
                bridge::long(bytes.as_ptr() as usize as i64),
                bridge::int(length as i32),
                jni::objects::JValue::Bool(first.into()).as_jni(),
            ];
            bridge.void(env, bridge.m.dr_chunks_raw, &args);
        });
        return;
    }
    bridge.with_env(|env| {
        // SAFETY: Java reads `bytes` synchronously during this call only; the caller does not
        // move or clear the backing memory until after the call returns.
        let direct = unsafe { env.new_direct_byte_buffer(bytes.as_ptr().cast_mut(), length)? };
        let args = [
            bridge::object(&direct),
            bridge::int(length as i32),
            jni::objects::JValue::Bool(first.into()).as_jni(),
        ];
        bridge.void(env, bridge.m.dr_chunks_direct, &args);
        Ok(())
    });
}

/// Dispatches one staged [`ChunkBatch`] in arrival order, preferring zero-copy runs straight
/// from the batch's single backing buffer through its checked [`ChunkBatch::framed_range`]
/// slice where `flush` can read them synchronously. Only chunks that must carry over to a later
/// call (or combine with carried-over bytes) are copied into `scratch`, in the same batches
/// [`Video::chunk`] would have made.
fn dispatch_batch(
    batch: &ChunkBatch,
    scratch: &mut ChunkScratch,
    mut flush: impl FnMut(&[u8], bool),
) -> i32 {
    let len = batch.len();
    let mut index = 0;
    while index < len {
        let chunk = batch.get(index).expect("chunk index within batch");
        // A packet that starts a frame drops what is left of the last one, as `ChunkBatch`
        // does for one-at-a-time `chunk()` calls.
        if chunk.first && !scratch.bytes.is_empty() {
            scratch.clear();
        }
        if !scratch.bytes.is_empty() {
            let dispatch = scratch.push_framed(&chunk);
            index += 1;
            if dispatch {
                flush(&scratch.bytes, scratch.first);
                scratch.clear();
            }
            continue;
        }
        // The scratch buffer is empty: find the longest contiguous run of this batch that
        // reaches a batch boundary (the frame's end, or the batch size) and hand it over in
        // place. The batch's chunks share one backing buffer, so the checked range slice is
        // directly the records-envelope bytes `flush` reads.
        let run_start = index;
        let mut run_bytes = 0usize;
        let mut j = index;
        let mut boundary = None;
        while j < len {
            let next = batch.get(j).expect("chunk index within batch");
            if j > run_start && next.first {
                // A frame starts before this unfinished run flushed: the run is dropped.
                break;
            }
            run_bytes = run_bytes.saturating_add(next.framed.len());
            if next.flags & PACKET_FRAME_END != 0 || run_bytes >= CHUNK_BATCH_BYTES {
                boundary = Some(j);
                break;
            }
            j += 1;
        }
        if let Some(end) = boundary {
            let first = batch.get(run_start).is_some_and(|chunk| chunk.first);
            let run = batch
                .framed_range(run_start..end + 1)
                .expect("a boundary within the batch has a framed range");
            flush(run, first);
            index = end + 1;
            continue;
        }
        // No boundary: buffer the run for the next call (or until the frame ends). A `first`
        // boundary drops the unfinished prefix instead of copying it.
        let stopped_at_first = j < len && batch.get(j).is_some_and(|chunk| chunk.first);
        if !stopped_at_first {
            for k in run_start..j {
                let Some(next) = batch.get(k) else {
                    break;
                };
                let dispatch = scratch.push_framed(&next);
                if dispatch {
                    flush(&scratch.bytes, scratch.first);
                    scratch.clear();
                }
            }
        }
        index = j;
    }
    len as i32
}

/// Dispatches a `VideoDecoder::chunks` slice of descriptors through the same batching as
/// [`dispatch_batch`], copying each chunk's framed bytes into `scratch` because the descriptors
/// need not share one backing buffer.
fn dispatch_chunks(
    chunks: &[VideoChunk<'_>],
    scratch: &mut ChunkScratch,
    mut flush: impl FnMut(&[u8], bool),
) -> i32 {
    for chunk in chunks {
        if scratch.push_framed(chunk) {
            flush(&scratch.bytes, scratch.first);
            scratch.clear();
        }
    }
    chunks.len() as i32
}

/// The size of a new frame array for `needed` bytes when the `capacity` one is too small: half as
/// large again, so frames that creep up in size (as a stream's do after its start) make a new
/// ~1 MB Java array, and garbage of the old one, a few times rather than at every new largest
/// frame. Java reads only the length each call passes.
fn grown_capacity(needed: usize, capacity: usize) -> usize {
    needed
        .max(capacity.saturating_add(capacity / 2))
        .min(i32::MAX as usize)
}

/// Early chunks collected before one call into Java: about two dozen packets, so a frame of
/// 800 KB (400 Mbps at 60 fps) takes some 25 calls rather than 600, and the frame's own submit
/// has at most this much left to push.
const CHUNK_BATCH_BYTES: usize = 32 * 1024;

/// Early chunks (`VideoDecoder::chunk`) for one `bridgeDrSubmitChunks` call, in the records
/// envelope's own layout: per packet its byte length, its flags and its payload. The buffer is
/// reused, so once it has grown a frame's chunks allocate nothing.
#[derive(Default)]
struct ChunkScratch {
    bytes: Vec<u8>,
    /// The batch starts with the first packet of a frame.
    first: bool,
}

impl ChunkScratch {
    /// Adds a packet; true when the batch should go now, because the packet ends the frame or
    /// the batch is full. A packet that starts a frame drops what is left of the last one, whose
    /// frame never came (the decoder thread takes chunks and frames in arrival order).
    fn push(&mut self, first: bool, flags: u32, payload: &[u8]) -> bool {
        if first {
            self.bytes.clear();
            self.first = true;
        }
        self.bytes.reserve(8 + payload.len());
        self.bytes
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(&flags.to_le_bytes());
        self.bytes.extend_from_slice(payload);
        flags & PACKET_FRAME_END != 0 || self.bytes.len() >= CHUNK_BATCH_BYTES
    }

    /// Adds a [`VideoChunk`] by copying its already-framed bytes into the scratch buffer.
    fn push_framed(&mut self, chunk: &VideoChunk<'_>) -> bool {
        if chunk.first {
            self.bytes.clear();
            self.first = true;
        }
        self.bytes.extend_from_slice(chunk.framed);
        chunk.flags & PACKET_FRAME_END != 0 || self.bytes.len() >= CHUNK_BATCH_BYTES
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.first = false;
    }
}

/// Whether a stream of `format` hands its picture data to Java in place, as a direct buffer the
/// renderer reads during the call, instead of copying it into a Java array first. PyroWave reads
/// it in native code, which saves both copies (Java's array and the renderer's own); it is on
/// unless `debug.nightjar.pyro_direct` is 0. MediaCodec copies it straight into the codec's input
/// buffer, one copy fewer; that follows the Debug setting "Video data straight to the decoder"
/// (`setting`, on by default since it measured slightly better on the Retroid), which
/// `debug.nightjar.codec_direct` 1 or 0 overrides.
fn direct_hand_off(format: u32, pyro_direct: &str, codec_direct: &str, setting: bool) -> bool {
    if format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
        pyro_direct != "0"
    } else {
        codec_direct == "1" || (codec_direct != "0" && setting)
    }
}

/// Single-pass summary of a frame's buffer layout for [`Video::submit`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct FrameLayout {
    /// Contiguous picture range when `direct` is enabled and all `PicData` buffers lie
    /// back-to-back; `None` when picture data must be copied through the reusable Java `byte[]`.
    picture: Option<std::ops::Range<usize>>,
    /// Minimum Java `byte[]` capacity needed (0 when `picture` is in place and there are no
    /// parameter sets).
    needed: usize,
    /// Whether any non-`PicData` parameter-set buffers (SPS/PPS/VPS) must be submitted first.
    has_param_sets: bool,
}

fn inspect_frame(buffers: &[FrameBuffer], total: usize, direct: bool) -> FrameLayout {
    let mut range: Option<std::ops::Range<usize>> = None;
    let mut split = false;
    let mut max_param = 0usize;
    let mut has_param_sets = false;
    for buffer in buffers {
        if buffer.kind == BufferType::PicData {
            if direct && !split {
                range = match range {
                    None => Some(buffer.range.clone()),
                    Some(r) if r.end == buffer.range.start => Some(r.start..buffer.range.end),
                    Some(_) => {
                        split = true;
                        None
                    }
                };
            }
        } else {
            has_param_sets = true;
            max_param = max_param.max(buffer.range.len());
        }
    }
    let picture = if direct && !split {
        range.filter(|r| !r.is_empty())
    } else {
        None
    };
    let needed = if picture.is_some() { max_param } else { total };
    FrameLayout {
        picture,
        needed,
        has_param_sets,
    }
}

/// Calls `visit` with each maximal contiguous byte range of `BufferType::PicData` in `buffers`,
/// coalescing adjacent packet ranges so the Java `byte[]` fallback copies whole runs in one
/// `SetByteArrayRegion` JNI call instead of once per RTP packet.
fn for_each_picdata_run<E>(
    buffers: &[FrameBuffer],
    mut visit: impl FnMut(std::ops::Range<usize>) -> Result<(), E>,
) -> Result<(), E> {
    let mut run: Option<std::ops::Range<usize>> = None;
    for buffer in buffers {
        if buffer.kind != BufferType::PicData || buffer.range.is_empty() {
            continue;
        }
        match run.as_mut() {
            Some(active) if active.end == buffer.range.start => {
                active.end = buffer.range.end;
            }
            Some(active) => {
                let finished = active.clone();
                *active = buffer.range.clone();
                visit(finished)?;
            }
            None => run = Some(buffer.range.clone()),
        }
    }
    if let Some(finished) = run {
        visit(finished)?;
    }
    Ok(())
}

/// The range of the frame's picture data, when its picture buffers lie back to back.
#[cfg(test)]
fn contiguous_picture(buffers: &[FrameBuffer]) -> Option<std::ops::Range<usize>> {
    inspect_frame(buffers, 0, true).picture
}

/// The Java array a frame needs: all of it, or with its picture in place only the largest
/// parameter set, which still goes through the array.
#[cfg(test)]
fn array_bytes(buffers: &[FrameBuffer], total: usize, picture_in_place: bool) -> usize {
    if !picture_in_place {
        return total;
    }
    buffers
        .iter()
        .filter(|b| b.kind != BufferType::PicData)
        .map(|b| b.range.len())
        .max()
        .unwrap_or(0)
}

fn decode_status(status: Option<i32>) -> DecodeStatus {
    if status == Some(DR_OK) {
        DecodeStatus::Ok
    } else {
        DecodeStatus::NeedIdr
    }
}

/// Records the first picture accepted by the decoder (`Some(DR_OK)`), returning true once so the
/// launch curtain is only notified after a frame actually reached the decoder.
fn mark_first_picture(pictured: &mut bool, status: Option<i32>) -> bool {
    if !*pictured && status == Some(DR_OK) {
        *pictured = true;
        true
    } else {
        false
    }
}

/// Cached `CLOCK_MONOTONIC` epoch of `session::now_us()`, in nanoseconds.
/// Both `Instant::now()` (behind `session::now_us()`) and `platform::monotonic_ns()` read the
/// monotonic clock, so their offset is constant for the process lifetime and avoids per-frame
/// clock syscalls in [`monotonic_ns_of`].
static SESSION_TO_MONOTONIC_OFFSET_NS: OnceLock<i64> = OnceLock::new();

fn session_to_monotonic_offset_ns() -> i64 {
    *SESSION_TO_MONOTONIC_OFFSET_NS.get_or_init(|| {
        let before_ns = platform::monotonic_ns();
        let now_us = session::now_us() as i64;
        let after_ns = platform::monotonic_ns();
        let mid_ns = before_ns + (after_ns - before_ns) / 2;
        mid_ns.saturating_sub(now_us.saturating_mul(1_000))
    })
}

/// CLOCK_MONOTONIC nanoseconds of a time on the session's microsecond clock.
fn monotonic_ns_of(session_us: u64) -> i64 {
    let clamped_us = session_us.min((i64::MAX / 1_000) as u64) as i64;
    session_to_monotonic_offset_ns().saturating_add(clamped_us * 1_000)
}

impl VideoDecoder for Video {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        let b = Arc::clone(&self.bridge);
        let args = [
            bridge::int(setup.format as i32),
            bridge::int(setup.width),
            bridge::int(setup.height),
            bridge::int(setup.fps),
        ];
        let buffer = b.with_env(|env| {
            let packing = [
                bridge::int(setup.chroma_packing as i32),
                bridge::int(setup.logical_width),
                bridge::int(setup.logical_height),
                bridge::int(setup.color_space),
                bridge::int(setup.color_range),
            ];
            let result = b.int(env, b.m.dr_setup_packing, &packing).unwrap_or(-1);
            if result != 0 {
                return Ok(Some(Err(result)));
            }
            let result = b.int(env, b.m.dr_setup, &args).unwrap_or(-1);
            if result != 0 {
                return Ok(Some(Err(result)));
            }
            // 32 KiB to start; it grows with the largest frame.
            let array = env.new_byte_array(32768)?;
            Ok(Some(Ok(env.new_global_ref(array)?)))
        });
        match buffer {
            Some(Ok(buffer)) => {
                self.buffer = Some(buffer);
                self.capacity = 32768;
                self.pyrowave = setup.format & VIDEO_FORMAT_MASK_PYROWAVE != 0;
                self.direct = direct_hand_off(
                    setup.format,
                    &platform::system_property(c"debug.nightjar.pyro_direct"),
                    &platform::system_property(c"debug.nightjar.codec_direct"),
                    self.codec_direct,
                );
                platform::info(&format!(
                    "Picture data goes to the renderer {}",
                    if self.direct {
                        "in place"
                    } else {
                        "through a Java array"
                    }
                ));
                Ok(())
            }
            Some(Err(code)) => Err(code),
            None => Err(-1),
        }
    }

    fn start(&mut self) {
        self.bridge.post(self.bridge.m.dr_start, &[]);
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        crate::engine::record_frame_capture_host_us(
            frame.number,
            frame.rtp_timestamp,
            frame.capture_start_host_us,
        );
        // Chunks still collected go first: the frame's end packet, which sends a batch, was lost.
        self.flush_chunks();
        let receive_ns = monotonic_ns_of(frame.receive_time_us);
        // Picture data in one piece goes to Java in place, as a direct buffer over the frame
        // that is only valid during the call; split picture data takes the array as before.
        let layout = inspect_frame(frame.buffers(), frame.data().len(), self.direct);
        let Self {
            bridge: b,
            buffer: frame_buffer,
            capacity,
            pyrowave,
            pictured,
            ..
        } = self;
        let status: Option<i32> = if *pyrowave
            && !layout.has_param_sets
            && let Some(picture) = layout.picture
        {
            // Primitive-only PyroWave submit: zero local refs, skipping Push/PopLocalFrame.
            let bytes = &frame.data()[picture];
            b.with_attached(|env| {
                let args = [
                    bridge::long(bytes.as_ptr() as usize as i64),
                    bridge::int(bytes.len() as i32),
                    bridge::int(BUFFER_TYPE_PICDATA),
                    bridge::int(frame.number as i32),
                    bridge::int(frame.frame_type as i32),
                    jni::objects::JValue::Char(frame.host_processing_latency).as_jni(),
                    bridge::long(frame.receive_time_us as i64),
                    bridge::long(frame.enqueue_time_us as i64),
                    bridge::long(receive_ns),
                    bridge::long(frame.presentation_time_us as i64),
                ];
                b.int(env, b.m.dr_submit_raw, &args)
            })
        } else if !layout.has_param_sets
            && let Some(picture) = layout.picture
        {
            // Common MediaCodec direct P-frame path: no parameter sets and contiguous picture
            // data, so skip the reusable Java array and per-packet buffer scan altogether.
            let bytes = &frame.data()[picture];
            b.with_env(|env| {
                // SAFETY: Java only reads the buffer, and only until the call returns (the
                // contract of bridgeDrSubmitDirectDecodeUnit); `frame` outlives the call, and the
                // local reference goes with with_env's frame.
                let direct =
                    unsafe { env.new_direct_byte_buffer(bytes.as_ptr().cast_mut(), bytes.len())? };
                let args = [
                    bridge::object(&direct),
                    bridge::int(bytes.len() as i32),
                    bridge::int(BUFFER_TYPE_PICDATA),
                    bridge::int(frame.number as i32),
                    bridge::int(frame.frame_type as i32),
                    jni::objects::JValue::Char(frame.host_processing_latency).as_jni(),
                    bridge::long(frame.receive_time_us as i64),
                    bridge::long(frame.enqueue_time_us as i64),
                    bridge::long(receive_ns),
                    bridge::long(frame.presentation_time_us as i64),
                ];
                Ok(b.int(env, b.m.dr_submit_direct, &args))
            })
        } else {
            let picture = layout.picture;
            let needed = layout.needed;
            b.with_env(|env| {
                if needed > *capacity || frame_buffer.is_none() {
                    let size = grown_capacity(needed, *capacity);
                    let array = env.new_byte_array(size as i32)?;
                    *frame_buffer = Some(env.new_global_ref(array)?);
                    *capacity = size;
                }
                let buffer = frame_buffer.as_ref().expect("allocated above");
                let array = byte_array(buffer);
                let submit = |env: &mut jni::JNIEnv, length: usize, kind: i32| {
                    let args = [
                        bridge::object(buffer.as_obj()),
                        bridge::int(length as i32),
                        bridge::int(kind),
                        bridge::int(frame.number as i32),
                        bridge::int(frame.frame_type as i32),
                        jni::objects::JValue::Char(frame.host_processing_latency).as_jni(),
                        bridge::long(frame.receive_time_us as i64),
                        bridge::long(frame.enqueue_time_us as i64),
                        bridge::long(receive_ns),
                        bridge::long(frame.presentation_time_us as i64),
                    ];
                    b.int(env, b.m.dr_submit, &args)
                };
                if layout.has_param_sets {
                    // Parameter sets go to the decoder on their own first, from the buffer's
                    // start, so they never overwrite picture data assembled into `array`.
                    for (kind, bytes) in frame.buffer_slices() {
                        if kind != BufferType::PicData {
                            env.set_byte_array_region(array, 0, bridge::jbytes(bytes))?;
                            let result = submit(env, bytes.len(), kind as i32);
                            if result != Some(DR_OK) {
                                return Ok(result);
                            }
                        }
                    }
                }
                let Some(picture) = picture else {
                    let data = frame.data();
                    let mut offset = 0;
                    for_each_picdata_run(frame.buffers(), |range| {
                        let bytes = &data[range];
                        env.set_byte_array_region(array, offset as i32, bridge::jbytes(bytes))?;
                        offset += bytes.len();
                        Ok::<(), jni::errors::Error>(())
                    })?;
                    return Ok(submit(env, offset, BUFFER_TYPE_PICDATA));
                };
                let bytes = &frame.data()[picture];
                // SAFETY: Native PyroWave reads `bytes` synchronously during this call only;
                // `frame` outlives the call, skipping NewDirectByteBuffer JNI upcalls.
                if *pyrowave {
                    let args = [
                        bridge::long(bytes.as_ptr() as usize as i64),
                        bridge::int(bytes.len() as i32),
                        bridge::int(BUFFER_TYPE_PICDATA),
                        bridge::int(frame.number as i32),
                        bridge::int(frame.frame_type as i32),
                        jni::objects::JValue::Char(frame.host_processing_latency).as_jni(),
                        bridge::long(frame.receive_time_us as i64),
                        bridge::long(frame.enqueue_time_us as i64),
                        bridge::long(receive_ns),
                        bridge::long(frame.presentation_time_us as i64),
                    ];
                    return Ok(b.int(env, b.m.dr_submit_raw, &args));
                }
                // SAFETY: Java only reads the buffer, and only until the call returns (the
                // contract of bridgeDrSubmitDirectDecodeUnit); `frame` outlives the call, and the
                // local reference goes with with_env's frame.
                let direct =
                    unsafe { env.new_direct_byte_buffer(bytes.as_ptr().cast_mut(), bytes.len())? };
                let args = [
                    bridge::object(&direct),
                    bridge::int(bytes.len() as i32),
                    bridge::int(BUFFER_TYPE_PICDATA),
                    bridge::int(frame.number as i32),
                    bridge::int(frame.frame_type as i32),
                    jni::objects::JValue::Char(frame.host_processing_latency).as_jni(),
                    bridge::long(frame.receive_time_us as i64),
                    bridge::long(frame.enqueue_time_us as i64),
                    bridge::long(receive_ns),
                    bridge::long(frame.presentation_time_us as i64),
                ];
                Ok(b.int(env, b.m.dr_submit_direct, &args))
            })
        };
        if mark_first_picture(pictured, status) {
            // After the frame went, so the curtain's word costs it no time.
            crate::launch_curtain::picture(b);
        }
        decode_status(status)
    }

    fn wants_early_chunks(&self) -> bool {
        self.early
    }

    fn chunk(&mut self, first: bool, flags: u32, payload: &[u8]) {
        if self.chunks.push(first, flags, payload) {
            self.flush_chunks();
        }
    }

    fn chunks(&mut self, chunks: &[VideoChunk<'_>]) -> i32 {
        let direct = self.direct;
        let pyrowave = self.pyrowave;
        let Self {
            bridge,
            buffer,
            capacity,
            chunks: scratch,
            ..
        } = self;
        dispatch_chunks(chunks, scratch, |bytes, first| {
            flush_bytes(bridge, buffer, capacity, direct, pyrowave, bytes, first);
        })
    }

    fn chunk_batch(&mut self, batch: &ChunkBatch) -> i32 {
        let direct = self.direct;
        let pyrowave = self.pyrowave;
        let Self {
            bridge,
            buffer,
            capacity,
            chunks: scratch,
            ..
        } = self;
        dispatch_batch(batch, scratch, |bytes, first| {
            flush_bytes(bridge, buffer, capacity, direct, pyrowave, bytes, first);
        })
    }

    fn stop(&mut self) {
        self.bridge.post(self.bridge.m.dr_stop, &[]);
    }

    fn cleanup(&mut self) {
        self.buffer = None;
        self.chunks.clear();
        self.bridge.post(self.bridge.m.dr_cleanup, &[]);
    }
}

/// What the stream's packets are, for [`Audio`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioMode {
    Opus,
    /// PCM samples (`bits` = 16 for s16le or 24 for packed 3-byte s24le), handed on as Java shorts.
    Pcm {
        bits: u8,
    },
    /// Whole AC3 or E-AC3 frames, handed on as bytes to a passthrough AudioTrack.
    Encoded,
}

/// The largest AC3 or E-AC3 frame: E-AC3's 11-bit `frmsiz` counts up to 2048 16-bit words.
const MAX_ENCODED_FRAME: usize = 4096;

/// "Mute in background" while another app is in front (`GameLifecycle.followFocusForAudio`):
/// decoded and concealed audio is handed on as silence, and AC3 or E-AC3 frames are left out as
/// lost ones, so the output keeps its timing and the sound comes back in step.
static BACKGROUND_MUTED: AtomicBool = AtomicBool::new(false);

pub fn set_background_muted(muted: bool) {
    BACKGROUND_MUTED.store(muted, Ordering::Relaxed);
}

fn background_muted() -> bool {
    BACKGROUND_MUTED.load(Ordering::Relaxed)
}

/// The stream's Opus decoder and its channel count. The decode thread decodes with it; the
/// AAudio callback conceals a stall with it ([`conceal`]) while that thread waits for packets.
static DECODER: Mutex<Option<(opus::Decoder, usize)>> = Mutex::new(None);

fn shared_decoder() -> MutexGuard<'static, Option<(opus::Decoder, usize)>> {
    DECODER.lock().unwrap_or_else(|p| p.into_inner())
}

/// Opus packet loss concealment of `frames` interleaved frames into `pcm`, for the AAudio callback
/// when the network stalls: the frames concealed, or 0 when the layout changed or the
/// decode thread holds it (the callback must not wait). `frames` is a multiple of 2.5 ms.
///
/// # Safety
/// `pcm` holds `frames * channels` samples.
pub unsafe extern "C" fn conceal(pcm: *mut i16, frames: i32, channels: i32) -> i32 {
    let mut guard = match DECODER.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return 0,
    };
    let Some((decoder, layout)) = guard.as_mut() else {
        return 0;
    };
    // SAFETY: the callback owns the interleaved buffer described above.
    unsafe {
        conceal_interleaved(pcm, frames, channels, *layout, |samples| {
            decoder.decode(None, samples, frames as usize)
        })
    }
}

/// # Safety
/// `pcm` must hold `frames * channels` writable samples when non-null.
unsafe fn conceal_interleaved(
    pcm: *mut i16,
    frames: i32,
    channels: i32,
    layout: usize,
    decode: impl FnOnce(&mut [i16]) -> i32,
) -> i32 {
    if pcm.is_null() || frames <= 0 || channels <= 0 || channels as usize != layout {
        return 0;
    }
    // SAFETY: the negotiated decoder layout matches the supplied buffer.
    let pcm = unsafe { std::slice::from_raw_parts_mut(pcm, frames as usize * layout) };
    let concealed = decode(pcm).max(0);
    if background_muted() {
        pcm.fill(0);
    }
    concealed
}

pub struct Audio {
    bridge: Arc<Bridge>,
    mode: AudioMode,
    /// The passthrough codecs this stream asked for, to say so when the stream plays Opus.
    passthrough: u8,
    pcm: Vec<i16>,
    channels: usize,
    sample_rate: u32,
    samples_per_frame: usize,
    array: Option<GlobalRef>,
    /// PCM (stereo and surround) tries the direct AAudio pointer path until Java reports a non-AAudio output.
    try_direct_audio: bool,
    /// An AC3 or E-AC3 frame over [`MAX_ENCODED_FRAME`] was dropped and logged.
    oversized_logged: bool,
    /// The session's lock-free pending-audio gauge, bound by the engine as soon as the session
    /// starts; reads take only atomics and never `ENGINE.audio_gauges`.
    gauges: Arc<OnceLock<AudioGauges>>,
}

impl Audio {
    pub fn new(bridge: Arc<Bridge>, passthrough: u8, gauges: Arc<OnceLock<AudioGauges>>) -> Self {
        Self {
            bridge,
            mode: AudioMode::Opus,
            passthrough,
            pcm: Vec::new(),
            channels: 0,
            sample_rate: 48_000,
            samples_per_frame: 0,
            array: None,
            try_direct_audio: false,
            oversized_logged: false,
            gauges,
        }
    }
}

/// The audio backlog in milliseconds from a session-owned gauge slot: lock-free (an atomic load
/// on the `OnceLock` plus the session's gauge atomics), 0 before the engine binds the session.
pub(crate) fn pending_audio_ms(gauges: &OnceLock<AudioGauges>) -> u32 {
    gauges.get().map_or(0, |g| g.pending_audio_ms())
}

/// The AC3 or E-AC3 frame to play: `None` for a lost frame, or one over [`MAX_ENCODED_FRAME`],
/// which no valid frame is. The first such frame of a stream is logged.
fn playable_frame<'a>(packet: Option<&'a [u8]>, logged: &mut bool) -> Option<&'a [u8]> {
    let frame = packet?;
    if frame.len() <= MAX_ENCODED_FRAME {
        return Some(frame);
    }
    if !*logged {
        *logged = true;
        platform::warn(&format!(
            "Dropped a {}-byte passthrough audio frame, over the {MAX_ENCODED_FRAME}-byte maximum; later ones are dropped unlogged",
            frame.len()
        ));
    }
    None
}

/// A PCM packet (s16le, interleaved) into `pcm`, or silence for a lost one. Returns the samples
/// written: the packet's, capped to `pcm`, or all of `pcm` for a lost packet.
pub fn pcm_s16le(packet: Option<&[u8]>, pcm: &mut [i16]) -> usize {
    match packet {
        Some(bytes) => {
            let samples = (bytes.len() / 2).min(pcm.len());
            for (out, pair) in pcm.iter_mut().zip(bytes.as_chunks::<2>().0) {
                *out = i16::from_le_bytes(*pair);
            }
            samples
        }
        None => {
            pcm.fill(0);
            pcm.len()
        }
    }
}

/// A 24-bit signed little-endian PCM packet (`s24le`, packed 3 bytes/sample, interleaved) unpacked
/// to `i16` into `pcm`, or silence for a lost one. Returns the samples written: the packet's,
/// capped to `pcm`, or all of `pcm` for a lost packet.
pub fn pcm_s24le(packet: Option<&[u8]>, pcm: &mut [i16]) -> usize {
    match packet {
        Some(bytes) => {
            let samples = (bytes.len() / 3).min(pcm.len());
            let dst = &mut pcm[..samples];
            let src = &bytes[..samples * 3];
            // Unpack 4 samples (12 bytes) per iteration via 3 u32 LE loads to avoid per-sample
            // byte-strided loads on the 200 Hz audio decode thread.
            let (dst_quads, dst_rem) = dst.as_chunks_mut::<4>();
            let (src_quads, src_rem) = src.as_chunks::<12>();
            for (out, chunk) in dst_quads.iter_mut().zip(src_quads) {
                let w0 = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let w1 = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                let w2 = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
                out[0] = (w0 >> 8) as u16 as i16;
                out[1] = w1 as u16 as i16;
                out[2] = ((w1 >> 24) | ((w2 & 0xFF) << 8)) as u16 as i16;
                out[3] = (w2 >> 16) as u16 as i16;
            }
            for (out, triple) in dst_rem.iter_mut().zip(src_rem.as_chunks::<3>().0) {
                *out = i16::from_le_bytes([triple[1], triple[2]]);
            }
            samples
        }
        None => {
            pcm.fill(0);
            pcm.len()
        }
    }
}

impl AudioRenderer for Audio {
    fn independent_init(&self) -> bool {
        true
    }

    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        use rubylight_protocol::audio_ext::{CODEC_AC3, CODEC_EAC3, CODEC_OPUS, CODEC_PCM};
        let b = Arc::clone(&self.bridge);
        if background_muted() {
            platform::info("Mute in background: the stream's audio starts silenced");
        }
        *shared_decoder() = None;
        let configuration = bridge::int(audio_configuration_to_int(setup.configuration));
        self.mode = match setup.codec {
            CODEC_OPUS => AudioMode::Opus,
            CODEC_PCM => AudioMode::Pcm {
                bits: setup.pcm_format.map_or(16, |f| f.bits),
            },
            CODEC_AC3 | CODEC_EAC3 => AudioMode::Encoded,
            other => {
                platform::error(&format!(
                    "The stream's audio codec {other} is not one this client plays"
                ));
                return Err(-1);
            }
        };
        record_audio_setup(setup);
        if self.mode == AudioMode::Opus && self.passthrough != 0 {
            // display_message is the startup error channel. Java reports the negotiated
            // fallback only after the renderer and the rest of the stream have started.
            platform::info("Audio passthrough was not negotiated. Starting Opus.");
        }
        if self.mode == AudioMode::Encoded {
            // The Java renderer opens an AC3 or E-AC3 AudioTrack, or refuses and says why.
            let args = [configuration, bridge::int(i32::from(setup.codec))];
            let result = b.with_env(|env| Ok(b.int(env, b.m.ar_init_encoded, &args).unwrap_or(-1)));
            if result != 0 {
                return Err(result);
            }
            let array = b.with_env(|env| {
                let array = env.new_byte_array(MAX_ENCODED_FRAME as i32)?;
                Ok(Some(env.new_global_ref(array)?))
            });
            if array.is_none() {
                b.post(b.m.ar_cleanup, &[]);
                return Err(-1);
            }
            self.array = array;
            return Ok(());
        }
        let opus_config = setup.opus;
        let sample_rate = resolved_audio_sample_rate(setup);
        let args = [
            configuration,
            bridge::int(sample_rate as i32),
            bridge::int(setup.samples_per_frame as i32),
        ];
        let result = b.with_env(|env| Ok(b.int(env, b.m.ar_init, &args).unwrap_or(-1)));
        if result != 0 {
            return Err(result);
        }
        self.channels = usize::from(setup.configuration.channel_count);
        self.sample_rate = sample_rate.max(8_000);
        if self.mode == AudioMode::Opus {
            let decoder = match opus::Decoder::new(
                opus_config.sample_rate,
                opus_config.channel_count,
                opus_config.streams,
                opus_config.coupled_streams,
                &opus_config.mapping,
            ) {
                Ok(decoder) => decoder,
                Err(code) => {
                    platform::error(&format!("Opus decoder creation failed: {code}"));
                    b.post(b.m.ar_cleanup, &[]);
                    return Err(-1);
                }
            };
            self.channels = usize::from(opus_config.channel_count);
            *shared_decoder() = Some((decoder, self.channels));
        }
        self.samples_per_frame = setup.samples_per_frame as usize;
        self.pcm = vec![0; self.channels * self.samples_per_frame];
        let length = self.pcm.len() as i32;
        let array = b.with_env(|env| {
            let array = env.new_short_array(length)?;
            Ok(Some(env.new_global_ref(array)?))
        });
        if array.is_none() {
            b.post(b.m.ar_cleanup, &[]);
            return Err(-1);
        }
        self.array = array;
        self.try_direct_audio = try_direct_audio_for_channels(self.channels);
        Ok(())
    }

    fn start(&mut self) {
        self.bridge.post(self.bridge.m.ar_start, &[]);
    }

    fn play(&mut self, packet: Option<&[u8]>) {
        if let Some(bytes) = packet {
            AUDIO_BYTES.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        let Self {
            bridge: b,
            mode,
            pcm: pcm_buf,
            channels,
            sample_rate,
            samples_per_frame,
            array,
            try_direct_audio,
            oversized_logged,
            gauges,
            ..
        } = self;
        let Some(array) = array.as_ref() else {
            return;
        };
        let samples = match *mode {
            AudioMode::Encoded => {
                // A lost frame writes nothing: the sink hears a gap, never a broken frame.
                let Some(frame) = playable_frame(packet, oversized_logged) else {
                    return;
                };
                if background_muted() {
                    return;
                }
                b.with_env(|env| {
                    env.set_byte_array_region(byte_array(array), 0, bridge::jbytes(frame))?;
                    b.void(
                        env,
                        b.m.ar_play_encoded,
                        &[
                            bridge::object(array.as_obj()),
                            bridge::int(frame.len() as i32),
                        ],
                    );
                    Ok(())
                });
                return;
            }
            AudioMode::Pcm { bits: 24 } => pcm_s24le(packet, pcm_buf),
            AudioMode::Pcm { .. } => pcm_s16le(packet, pcm_buf),
            AudioMode::Opus => {
                // AAudio can already have played this loss. Ask before
                // advancing Opus a second time, never while holding its lock.
                // Real packets still have to update the decoder even if late.
                if packet.is_none() && *try_direct_audio {
                    let pending = pending_audio_ms(gauges) as i32;
                    if b.with_attached(|env| {
                        b.int(
                            env,
                            b.m.ar_skip_lost,
                            &[bridge::int(*samples_per_frame as i32), bridge::int(pending)],
                        ) == Some(1)
                    }) {
                        return;
                    }
                }
                let decoded = match shared_decoder().as_mut() {
                    Some((decoder, _)) => decoder.decode(packet, pcm_buf, *samples_per_frame),
                    None => return,
                };
                if decoded <= 0 {
                    return;
                }
                (decoded as usize * *channels).min(pcm_buf.len())
            }
        };
        if background_muted() {
            pcm_buf[..samples].fill(0);
        }
        let pcm = &pcm_buf[..samples];
        crate::audio_haptics::tap_pcm(pcm, *channels, *sample_rate);
        let pending_ms = pending_audio_ms(gauges) as i32;
        if *try_direct_audio {
            // Primitive-only AAudio direct path: allocates zero local refs, skipping Push/PopLocalFrame.
            let played = b.with_attached(|env| {
                let status = b.int(
                    env,
                    b.m.ar_play_direct,
                    &[
                        bridge::long(pcm.as_ptr() as usize as i64),
                        bridge::int(samples as i32),
                        bridge::int(pending_ms),
                    ],
                );
                match direct_audio_outcome(status) {
                    DirectAudioOutcome::Played { echo_output_ms } => {
                        if let Some(output_ms) = echo_output_ms {
                            crate::echo::tap_reference(pcm, *channels, *sample_rate, output_ms);
                        }
                        true
                    }
                    DirectAudioOutcome::FallbackToArray { disable_direct } => {
                        if disable_direct {
                            *try_direct_audio = false;
                        }
                        false
                    }
                }
            });
            if played {
                return;
            }
        }
        b.with_env(|env| {
            let shorts = <&JShortArray>::from(array.as_obj());
            env.set_short_array_region(shorts, 0, pcm)?;
            b.void(
                env,
                b.m.ar_play_pending,
                &[
                    bridge::object(array.as_obj()),
                    bridge::int(samples as i32),
                    bridge::int(pending_ms),
                ],
            );
            Ok(())
        });
    }

    fn stop(&mut self) {
        self.bridge.post(self.bridge.m.ar_stop, &[]);
    }

    fn cleanup(&mut self) {
        reset_audio_stream_stats();
        crate::audio_haptics::on_audio_cleanup();
        *shared_decoder() = None;
        self.array = None;
        self.try_direct_audio = false;
        self.bridge.post(self.bridge.m.ar_cleanup, &[]);
    }
}

fn try_direct_audio_for_channels(channels: usize) -> bool {
    channels > 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectAudioOutcome {
    Played { echo_output_ms: Option<i32> },
    FallbackToArray { disable_direct: bool },
}

fn direct_audio_outcome(status: Option<i32>) -> DirectAudioOutcome {
    match status {
        Some(code) if code > 0 => DirectAudioOutcome::Played {
            echo_output_ms: ((code & 3) == 3).then_some(code >> 2),
        },
        Some(-1) => DirectAudioOutcome::FallbackToArray {
            disable_direct: true,
        },
        _ => DirectAudioOutcome::FallbackToArray {
            disable_direct: false,
        },
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pcm_tests {
    use super::*;

    #[test]
    fn concealment_writes_only_the_matching_interleaved_layout() {
        for channels in [2, 6, 8, 12] {
            let count = 240 * channels as usize;
            let mut pcm = vec![-1; count + 2];
            // SAFETY: guards surround the advertised 240 interleaved frames.
            unsafe {
                let dst = pcm.as_mut_ptr().add(1);
                let made = conceal_interleaved(dst, 240, channels, channels as usize, |block| {
                    assert_eq!(block.len(), count);
                    block.fill(1000);
                    240
                });
                assert_eq!(made, 240);
                assert!(pcm[1..=count].iter().all(|&s| s == 1000 || s == 0));
                assert_eq!((pcm[0], pcm[count + 1]), (-1, -1));
                assert_eq!(
                    conceal_interleaved(dst, 240, channels, 1, |_| panic!("layout changed")),
                    0
                );
            }
        }
    }

    #[test]
    fn pcm_s24le_unpacks_packed_24bit_signed_samples_and_handles_loss() {
        // +max (0x7FFFFF -> +32767), -1.0 (0x800000 -> -32768), +0.5 (0x400000 -> +16384), -1 (0xFFFFFF -> -1)
        let packet = [
            0xFF, 0xFF, 0x7F, // +0x7FFFFF
            0x00, 0x00, 0x80, // -0x800000
            0x00, 0x00, 0x40, // +0x400000
            0xFF, 0xFF, 0xFF, // -1
        ];
        let mut out = [0i16; 6];
        assert_eq!(pcm_s24le(Some(&packet), &mut out), 4);
        assert_eq!(out[..4], [32767, -32768, 16384, -1]);

        // Packet larger than output buffer caps cleanly to `pcm.len()` without overread.
        let mut small = [0i16; 2];
        assert_eq!(pcm_s24le(Some(&packet), &mut small), 2);
        assert_eq!(small, [32767, -32768]);

        // Trailing partial bytes (< 3) are ignored cleanly.
        let truncated = [0x00, 0x00, 0x40, 0xAA, 0xBB];
        let mut single = [0i16; 4];
        assert_eq!(pcm_s24le(Some(&truncated), &mut single), 1);
        assert_eq!(single[0], 16384);

        // Lost packet fills all of `pcm` with silence.
        out.fill(42);
        assert_eq!(pcm_s24le(None, &mut out), 6);
        assert!(out.iter().all(|&s| s == 0));

        // Quad-unpacked fast path + tail match reference byte unpacking across all remainder mod 4.
        for count in 0..=25usize {
            let bytes: Vec<u8> = (0..count * 3)
                .map(|i| ((i * 73 + 19) & 0xFF) as u8)
                .collect();
            let mut actual = vec![0i16; count];
            assert_eq!(pcm_s24le(Some(&bytes), &mut actual), count);
            let expected: Vec<i16> = bytes
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| i16::from_le_bytes([t[1], t[2]]))
                .collect();
            assert_eq!(actual, expected, "mismatch at count={count}");
        }
    }

    #[test]
    fn direct_audio_enables_stereo_and_surround_channel_counts() {
        assert!(!try_direct_audio_for_channels(0));
        assert!(try_direct_audio_for_channels(2));
        assert!(try_direct_audio_for_channels(6));
        assert!(try_direct_audio_for_channels(8));
    }

    #[test]
    fn monotonic_ns_of_caches_offset_and_tracks_monotonic_clock() {
        let now_us = session::now_us();
        let approx_ns = monotonic_ns_of(now_us);
        assert!(
            SESSION_TO_MONOTONIC_OFFSET_NS.get().is_some(),
            "offset must be cached after first conversion"
        );
        let actual_ns = platform::monotonic_ns();
        let diff_ns = (actual_ns - approx_ns).abs();
        assert!(
            diff_ns < 50_000_000,
            "cached monotonic_ns_of drifted from CLOCK_MONOTONIC by {diff_ns} ns"
        );
        assert_eq!(
            monotonic_ns_of(now_us + 12_345) - approx_ns,
            12_345_000,
            "cached offset preserves exact microsecond-to-nanosecond deltas"
        );
    }
}
