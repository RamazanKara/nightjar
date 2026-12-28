//! Phase 4 of the native FFmpeg-free desktop decoders (`docs/designs/30-native-desktop-decoders.md`):
//! a stateful V4L2 M2M decode session for Linux (H.264 and HEVC), the counterpart of the
//! Vulkan Video session in `vk_decode`. The kernel driver owns the DPB: an access unit goes out
//! on the OUTPUT_MPLANE queue and finished pictures come back on the CAPTURE_MPLANE queue as
//! DMA-BUFs (exported with `VIDIOC_EXPBUF`), leased to the presenter one buffer at a time.
//!
//! Probe semantics mirror FFmpeg's `*_v4l2m2m` decoders (`libavcodec/v4l2_m2m_dec.c`), which
//! scan `/dev/video*`, `VIDIOC_QUERYCAP`, and accept a node whose caps say M2M multiplanar
//! (`V4L2_CAP_VIDEO_M2M_MPLANE`, or capture+output MPLANE), then `VIDIOC_ENUM_FMT` for both
//! queues. FFmpeg also presets the stream size at open (`avctx->coded_width/height` copied into
//! both queues), so the driver's first `V4L2_EVENT_SOURCE_CHANGE` is not a reinit; this module
//! does the same with the parser's coded size.
//!
//! Stateful semantics (the pipeline rung in `stream::pipeline::v4l2_direct` relies on these):
//! queueing and dequeueing are asynchronous — [`Session::queue_picture`] copies one access
//! unit to the OUTPUT queue and returns, and pictures come back from
//! [`Session::next_picture`]/[`Session::try_next_picture`] in display order (the driver
//! reorders internally; the caller attributes each picture to its access unit by FIFO and
//! never reorders the presenter queue itself). A lease keeps its capture buffer out of the
//! driver until it drops, which requeues the buffer.
//!
//! Flush is [`Session::flush`]: STREAMOFF both queues, reset the queue accounting for every
//! buffer not leased to a shown picture, STREAMON and requeue the free capture buffers. It
//! uses only ioctls this module already defines and asserts (18/19), not `VIDIOC_DECODER_CMD`,
//! whose `v4l2_decoder_cmd` this module does not define. Stream end (EOS) is closing the
//! session: dropping it streams off both queues, as the driver drops it at stream end.
//!
//! A capture-format change mid-stream (resolution or bit depth moving after open) is not
//! rebuilt under leased pictures and not hidden: the session subscribes to
//! `V4L2_EVENT_SOURCE_CHANGE` (`POLLPRI`), falls back to re-probing `VIDIOC_G_FMT` on
//! `EPIPE` / empty `V4L2_BUF_FLAG_LAST` capture dequeues when events are unsubscribed, and
//! fails with [`V4l2DecodeError::SourceChanged`] on mismatch (and a capture buffer flagged
//! `V4L2_BUF_FLAG_ERROR` fails the dequeue likewise). The caller refuses the rung visibly
//! (sticky FFmpeg fallback) instead of decoding garbage or reinitialising silently.
//!
//! The pure mapping and queue-accounting parts (fourccs, profile/level control values, capture
//! buffer counts, DMA-BUF layer layout, [`CaptureLedger`]) are unconditional so they test on any
//! host; the `#[repr(C)]` UAPI structs and the session are `#[cfg(target_os = "linux")]`. Struct
//! layouts and ioctl numbers/sizes are taken from the kernel UAPI headers (`linux/videodev2.h`,
//! `linux/v4l2-controls.h`: `v4l2_buffer` is 88 bytes, `v4l2_format` 208, `VIDIOC_EXPBUF` nr 16
//! over a 64-byte `v4l2_exportbuffer`) and asserted in the linux test module below. Targets are
//! assumed 64-bit (`struct timeval`, plane `userptr` unions) and generic-arch ioctl encoding
//! (x86_64/aarch64/riscv64); elsewhere the open fails visibly with `Unsupported`.
#![cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "the session is Linux-only; the pure mapping is tested on every host"
    )
)]

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use super::types::{Codec, CodecParams, HevcParams};

/// `v4l2_fourcc(a, b, c, d)` (`linux/videodev2.h`): little-endian four-character code.
pub const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

/// `V4L2_PIX_FMT_H264` (H.264 with start codes, i.e. Annex B access units as parsed here).
pub const PIX_FMT_H264: u32 = fourcc(b"H264");
/// `V4L2_PIX_FMT_HEVC`.
pub const PIX_FMT_HEVC: u32 = fourcc(b"HEVC");
/// `V4L2_PIX_FMT_NV12` (8-bit 4:2:0 semi-planar).
pub const PIX_FMT_NV12: u32 = fourcc(b"NV12");
/// `V4L2_PIX_FMT_P010` (10-bit 4:2:0 semi-planar; `linux/videodev2.h` since kernel 6.5-ish,
/// and FFmpeg's `v4l2_fmt.c` patch in `ffmpeg-patches/` defines it the same way).
pub const PIX_FMT_P010: u32 = fourcc(b"P010");

/// DRM formats of the two layers a decoded picture imports as (mirrors `crate::dmabuf`):
/// NV12 is `R8` luma + `GR88` chroma; P010 is `R16` + `GR32`.
pub const DRM_FORMAT_R8: u32 = fourcc(b"R8  ");
pub const DRM_FORMAT_GR88: u32 = fourcc(b"GR88");
pub const DRM_FORMAT_R16: u32 = fourcc(b"R16 ");
pub const DRM_FORMAT_GR32: u32 = fourcc(b"GR32");

/// `V4L2_BUF_FLAG_ERROR` / `V4L2_BUF_FLAG_LAST` (`linux/videodev2.h`).
pub const BUF_FLAG_ERROR: u32 = 0x0000_0040;
pub const BUF_FLAG_LAST: u32 = 0x0010_0000;

/// Whether a dequeued capture buffer is an empty `V4L2_BUF_FLAG_LAST` marker
/// (signals dynamic resolution / source change before `-EPIPE` when events are unsubscribed).
pub fn is_empty_last_capture_buffer(
    flags: u32,
    planes_bytesused: impl IntoIterator<Item = u32>,
) -> bool {
    flags & BUF_FLAG_LAST != 0 && planes_bytesused.into_iter().all(|bytes| bytes == 0)
}

/// OUTPUT queue depth requested at open. The driver may grant fewer; the granted count rules.
pub const OUTPUT_BUFFERS_REQUESTED: u32 = 8;
/// How long [`Session::next_picture`] waits for a finished capture buffer before `Timeout`
/// (the same bound as the Vulkan session's pipeline wait).
pub const PICTURE_WAIT_MS: i32 = 5_000;

/// The OUTPUT (encoded) fourcc for `codec`; `None` for codecs this module does not open
/// (AV1 stateful V4L2 exists, but Phase 4 is H.264 + HEVC).
pub fn encoded_fourcc(codec: Codec) -> Option<u32> {
    match codec {
        Codec::H264 => Some(PIX_FMT_H264),
        Codec::Hevc => Some(PIX_FMT_HEVC),
        Codec::Av1 => None,
    }
}

/// The CAPTURE (decoded) fourcc for a stream's luma bit depth: NV12 at 8 bit, P010 at 10 bit.
pub fn capture_fourcc(bit_depth_luma: u8) -> Option<u32> {
    match bit_depth_luma {
        8 => Some(PIX_FMT_NV12),
        10 => Some(PIX_FMT_P010),
        _ => None,
    }
}

/// CAPTURE queue depth for a stream: its reference count plus display slack, clamped so a
/// pathological SPS cannot ask the driver for an unbounded pool.
pub fn capture_buffer_count(max_num_ref_frames: u32) -> u32 {
    max_num_ref_frames.saturating_add(2).clamp(4, 16)
}

/// `V4L2_CID_MPEG_VIDEO_H264_PROFILE` value (`V4L2_CID_CODEC_BASE + 363`, `linux/v4l2-controls.h`)
/// for an SPS `profile_idc`. Constrained Baseline is profile 66 with the constraint-set-1 flag.
pub fn h264_profile_control(profile_idc: u32, constrained_baseline: bool) -> Option<i32> {
    Some(match profile_idc {
        66 if constrained_baseline => 1, // V4L2_MPEG_VIDEO_H264_PROFILE_CONSTRAINED_BASELINE
        66 => 0,                         // V4L2_MPEG_VIDEO_H264_PROFILE_BASELINE
        77 => 2,                         // MAIN
        88 => 3,                         // EXTENDED
        100 => 4,                        // HIGH
        110 => 5,                        // HIGH_10
        122 => 6,                        // HIGH_422
        244 => 7,                        // HIGH_444_PREDICTIVE
        44 => 3, // CAVLC_444_INTRA has no V4L2 value; extended is closest (unused by streams)
        _ => return None,
    })
}

/// `V4L2_CID_MPEG_VIDEO_H264_LEVEL` value (`V4L2_CID_CODEC_BASE + 359`) for an SPS `level_idc`:
/// the V4L2 enum walks 1.0, 1b, 1.1 … 6.2 in order, so 1b (level_idc 9) is the only irregularity.
pub fn h264_level_control(level_idc: u32) -> Option<i32> {
    const LEVELS: [u32; 20] = [
        10, 9, 11, 12, 13, 20, 21, 22, 30, 31, 32, 40, 41, 42, 50, 51, 52, 60, 61, 62,
    ];
    LEVELS
        .iter()
        .position(|&level| level == level_idc)
        .map(|index| index as i32)
}

/// `V4L2_CID_MPEG_VIDEO_HEVC_PROFILE` value (`V4L2_CID_CODEC_BASE + 615`) for an HEVC
/// `general_profile_idc`: 1 Main, 2 Main 10, 3 Main Still Picture (V4L2 order differs).
pub fn hevc_profile_control(profile_idc: u8) -> Option<i32> {
    Some(match profile_idc {
        1 => 0, // V4L2_MPEG_VIDEO_HEVC_PROFILE_MAIN
        3 => 1, // V4L2_MPEG_VIDEO_HEVC_PROFILE_MAIN_STILL_PICTURE
        2 => 2, // V4L2_MPEG_VIDEO_HEVC_PROFILE_MAIN_10
        _ => return None,
    })
}

/// `V4L2_CID_MPEG_VIDEO_HEVC_LEVEL` value (`V4L2_CID_CODEC_BASE + 616`) for an HEVC
/// `general_level_idc` (30 per level step: level 4 is 120, 4.1 is 123, …).
pub fn hevc_level_control(level_idc: u32) -> Option<i32> {
    const LEVELS: [u32; 13] = [30, 60, 63, 90, 93, 120, 123, 150, 153, 156, 180, 183, 186];
    LEVELS
        .iter()
        .position(|&level| level == level_idc)
        .map(|index| index as i32)
}

/// Why a V4L2 session could not be probed/opened or a picture could not be queued/dequeued.
/// Mirrors `VkDecodeError`'s shape: typed and visible, never a silent fallback or a panic.
#[derive(Debug)]
pub enum V4l2DecodeError {
    /// No device, capability set or format list offers this session; the message names what
    /// was probed and what was missing.
    Unsupported(String),
    /// An ioctl/open/poll/dup/mmap failed (`errno`, operation).
    Io(i32, &'static str),
    /// No capture buffer finished within [`PICTURE_WAIT_MS`].
    Timeout,
    /// Session parameters this module refuses (codec, bit depth, chroma, size, 32-bit target).
    BadParams(&'static str),
    /// Every capture buffer is leased to a shown picture (or every output buffer is still in
    /// the driver): queueing more would overwrite or stall, so the caller drops a lease or
    /// dequeues a picture and retries.
    PipelineFull,
    /// The capture format moved after open (a mid-stream source change: resolution or
    /// bit depth). The session is refused visibly by the caller, never silently rebuilt
    /// under pictures leased from the old format.
    SourceChanged,
    /// The access unit is larger than the OUTPUT buffer the driver granted.
    AuTooLarge { needed: usize, capacity: usize },
    /// A size computation overflowed.
    Overflow,
}

impl fmt::Display for V4l2DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(why) => write!(f, "unsupported: {why}"),
            Self::Io(errno, op) => write!(f, "{op} failed (errno {errno})"),
            Self::Timeout => write!(f, "no decoded picture within {PICTURE_WAIT_MS} ms"),
            Self::BadParams(why) => write!(f, "session parameters refused: {why}"),
            Self::PipelineFull => write!(f, "every driver buffer is queued or leased"),
            Self::SourceChanged => write!(f, "capture format changed mid-stream (source change)"),
            Self::AuTooLarge { needed, capacity } => {
                write!(
                    f,
                    "access unit of {needed} bytes exceeds the {capacity}-byte output buffer"
                )
            }
            Self::Overflow => write!(f, "size computation overflowed"),
        }
    }
}

impl std::error::Error for V4l2DecodeError {}

impl From<std::io::Error> for V4l2DecodeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.raw_os_error().unwrap_or(-1), "i/o")
    }
}

type Result<T> = std::result::Result<T, V4l2DecodeError>;

fn unsupported<T>(why: impl Into<String>) -> Result<T> {
    Err(V4l2DecodeError::Unsupported(why.into()))
}

/// Monotonic session generation: bumped per opened session, stamped on every lease so a
/// presenter can tell a stale picture of a dead session from a live one (as in `vk_decode`).
static SESSION_GENERATION: AtomicU64 = AtomicU64::new(0);

fn next_session_generation() -> u64 {
    SESSION_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
}

/// One plane of a decoded picture: its byte offset in its DMA-BUF object, row stride in bytes
/// and allocation size. For a multiplanar NV12/P010 capture queue the chroma may live in the
/// same object after the luma (offset = stride × aligned height) or in its own object
/// (offset 0); [`dmabuf_layers`] turns these into the importer's layer list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneLayout {
    pub offset: u32,
    pub stride: u32,
    pub size: u32,
}

/// One layer of the DMA-BUF descriptor the presenter builds from a lease, in `crate::dmabuf`'s
/// terms: a DRM fourcc, the object (exported fd index) it lives in, and offset/pitch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmabufLayer {
    pub drm_format: u32,
    pub object: usize,
    pub offset: u32,
    pub pitch: u32,
}

/// Combines a capture buffer's base [`PlaneLayout`] (recorded from `QUERYBUF`/`S_FMT`) with
/// the per-dequeue `v4l2_plane::data_offset` reported by `VIDIOC_DQBUF`. Drivers that place
/// luma or chroma after an alignment header inside a DMABUF report a non-zero `data_offset`.
/// Returns `None` if `offset` would reach or exceed the plane's allocation size.
pub fn lease_plane_layout(base: PlaneLayout, data_offset: u32) -> Option<PlaneLayout> {
    let offset = base.offset.checked_add(data_offset)?;
    (offset < base.size).then_some(PlaneLayout {
        offset,
        stride: base.stride,
        size: base.size,
    })
}

/// Parses a `/dev` entry name like `"video19"` into its numeric node index (`19`).
pub fn parse_video_device_index(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("video")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Lists all `/dev/video*` device paths in `dir`, ordered numerically by node index so drivers
/// registered above `/dev/video15` (e.g. Raspberry Pi `/dev/video19`, Qualcomm `/dev/video32`)
/// are discovered alongside low-numbered nodes.
pub fn video_device_paths_in(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(u32, String)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name();
            let text = name.to_str()?;
            let index = parse_video_device_index(text)?;
            Some((index, entry.path().to_string_lossy().into_owned()))
        })
        .collect();
    found.sort_by(|(idx_a, path_a), (idx_b, path_b)| {
        idx_a.cmp(idx_b).then_with(|| path_a.cmp(path_b))
    });
    found.into_iter().map(|(_, path)| path).collect()
}

/// Computes the next `poll(2)` timeout in milliseconds from a deadline and current time.
/// Returns `None` once a positive-timeout deadline has expired.
pub fn remaining_poll_ms(
    deadline: Option<std::time::Instant>,
    now: std::time::Instant,
    initial_timeout_ms: i32,
) -> Option<i32> {
    if initial_timeout_ms < 0 {
        return Some(-1);
    }
    if initial_timeout_ms == 0 {
        return Some(0);
    }
    let deadline = deadline?;
    if now >= deadline {
        return None;
    }
    let rem_ms = deadline.duration_since(now).as_millis();
    Some(rem_ms.clamp(1, i32::MAX as u128) as i32)
}

/// The two layers (`R8`/`GR88` for NV12, `R16`/`GR32` for P010) of a picture whose capture
/// planes are `planes`, at the driver's aligned height `format_height`. One plane means both
/// layers share object 0, chroma right after the luma rows; two or more planes are separate
/// objects. `None` for any other capture format or plane count.
pub fn dmabuf_layers(
    capture: u32,
    planes: &[PlaneLayout],
    format_height: u32,
) -> Option<[DmabufLayer; 2]> {
    let (luma, chroma) = match capture {
        PIX_FMT_NV12 => (DRM_FORMAT_R8, DRM_FORMAT_GR88),
        PIX_FMT_P010 => (DRM_FORMAT_R16, DRM_FORMAT_GR32),
        _ => return None,
    };
    let (luma_layer, chroma_layer) = match planes {
        [only] => {
            let chroma_offset = only
                .offset
                .checked_add(only.stride.checked_mul(format_height)?)?;
            (
                DmabufLayer {
                    drm_format: luma,
                    object: 0,
                    offset: only.offset,
                    pitch: only.stride,
                },
                DmabufLayer {
                    drm_format: chroma,
                    object: 0,
                    offset: chroma_offset,
                    pitch: only.stride,
                },
            )
        }
        [first, second, ..] => (
            DmabufLayer {
                drm_format: luma,
                object: 0,
                offset: first.offset,
                pitch: first.stride,
            },
            DmabufLayer {
                drm_format: chroma,
                object: 1,
                offset: second.offset,
                pitch: second.stride,
            },
        ),
        _ => return None,
    };
    Some([luma_layer, chroma_layer])
}

/// The capture format latched at open and read back at dequeue: size, pixelformat, plane
/// count and each plane's `(bytesperline, sizeimage)` (`v4l2_plane_pix_format`, slots at or
/// after `num_planes` zeroed). Pure data so the validation and source-change decisions test
/// on any host without the Linux-only UAPI structs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureFormatSnapshot {
    pub width: u32,
    pub height: u32,
    pub pixelformat: u32,
    pub num_planes: u8,
    pub planes: [(u32, u32); 8],
}

/// Validates the `VIDIOC_S_FMT` capture answer against the request and returns the snapshot
/// to latch. The driver may adjust dimensions and plane layout, so the returned values rule
/// — but only when the returned pixelformat is the requested NV12/P010, width/height are
/// non-zero, and the layout is the one this session can lease (one or two planes, each with
/// a non-zero `sizeimage`). Anything else is [`V4l2DecodeError::Unsupported`]: refusing
/// visibly beats leasing a picture whose layout nobody checked.
pub fn validated_capture_format(
    requested_pixelformat: u32,
    returned: CaptureFormatSnapshot,
) -> Result<CaptureFormatSnapshot> {
    if returned.pixelformat != requested_pixelformat {
        return Err(V4l2DecodeError::Unsupported(format!(
            "capture S_FMT returned pixelformat {:#x}, expected requested {:#x}",
            returned.pixelformat, requested_pixelformat
        )));
    }
    if returned.width == 0 || returned.height == 0 {
        return Err(V4l2DecodeError::Unsupported(format!(
            "capture S_FMT returned zero size {}x{}",
            returned.width, returned.height
        )));
    }
    if !(1..=2).contains(&returned.num_planes) {
        return Err(V4l2DecodeError::Unsupported(format!(
            "capture S_FMT returned {} planes, expected 1 or 2",
            returned.num_planes
        )));
    }
    if returned.planes[..usize::from(returned.num_planes)]
        .iter()
        .any(|&(_, sizeimage)| sizeimage == 0)
    {
        return Err(V4l2DecodeError::Unsupported(
            "capture S_FMT returned a plane with zero sizeimage".to_owned(),
        ));
    }
    let mut accepted = returned;
    for slot in &mut accepted.planes[usize::from(returned.num_planes)..] {
        *slot = (0, 0);
    }
    Ok(accepted)
}

/// Whether a capture format read back at dequeue differs from the format latched at open —
/// width, height, pixelformat, plane count or any plane's stride/size: the source-change
/// decision [`Session::next_picture`] makes before every `DQBUF` (see the module header).
/// Pure so the decision tests on any host.
pub fn capture_format_changed(
    expected: &CaptureFormatSnapshot,
    actual: &CaptureFormatSnapshot,
) -> bool {
    expected != actual
}

/// `DRM_FORMAT_MOD_INVALID` (`crate::dmabuf`): an EXPBUF object names no modifier, so the
/// descriptor carries the same "driver named none" value a VA-API export without one does.
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// Builds the importer's [`crate::dmabuf::Descriptor`] for one leased picture from its
/// planes (dup'd fd + layout each, in capture-plane order) at coded `width`×`height` with
/// the driver's aligned capture height (what [`dmabuf_layers`] splits one plane by). Pure:
/// the presenter (`upload_v4l2`) and its tests build descriptors from fake fds on any host,
/// while the Linux lease method feeds it the real dup'd fds. `None` for any capture format
/// or plane count [`dmabuf_layers`] refuses.
pub fn dmabuf_descriptor(
    capture: u32,
    planes: &[(i32, PlaneLayout)],
    width: u32,
    height: u32,
    aligned_height: u32,
) -> Option<crate::dmabuf::Descriptor> {
    let layouts: Vec<PlaneLayout> = planes.iter().map(|&(_, layout)| layout).collect();
    let layers = dmabuf_layers(capture, &layouts, aligned_height)?;
    if planes.is_empty() || planes.len() > 4 {
        return None;
    }
    let mut descriptor = crate::dmabuf::Descriptor {
        fourcc: capture,
        width,
        height,
        num_objects: planes.len() as u32,
        num_layers: layers.len() as u32,
        ..Default::default()
    };
    for (index, &(fd, layout)) in planes.iter().enumerate() {
        descriptor.objects[index] = crate::dmabuf::Object {
            fd,
            size: layout.size,
            drm_format_modifier: DRM_FORMAT_MOD_INVALID,
        };
    }
    for (index, layer) in layers.iter().enumerate() {
        if layer.object >= planes.len() {
            return None;
        }
        descriptor.layers[index] = crate::dmabuf::Layer {
            drm_format: layer.drm_format,
            num_planes: 1,
            object_index: [layer.object as u32, 0, 0, 0],
            offset: [layer.offset, 0, 0, 0],
            pitch: [layer.pitch, 0, 0, 0],
        };
    }
    Some(descriptor)
}

/// What the probe found at one `/dev/video*` node: enough to say why it was or was not opened
/// as a decoder (the `nightjar:` log line on failure names these).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub path: String,
    pub driver: String,
    pub card: String,
    pub version: u32,
    /// Effective capabilities (`device_caps` when `V4L2_CAP_DEVICE_CAPS` says so, else
    /// `capabilities`): the probe accepts M2M-MPLANE, or capture+output MPLANE together.
    pub effective_caps: u32,
    /// `VIDIOC_ENUM_FMT` fourccs of the OUTPUT_MPLANE queue (encoded formats on a decoder).
    pub output_formats: Vec<u32>,
    /// `VIDIOC_ENUM_FMT` fourccs of the CAPTURE_MPLANE queue (raw formats on a decoder).
    pub capture_formats: Vec<u32>,
}

impl DeviceInfo {
    /// Whether this node classified as an M2M decoder in the probe.
    pub fn is_decoder(&self) -> bool {
        is_decoder_caps(self.effective_caps)
    }

    /// Whether it offers both an encoded format for `codec` and the wanted capture format.
    pub fn offers(&self, codec: Codec, capture: u32) -> bool {
        self.is_decoder()
            && encoded_fourcc(codec).is_some_and(|encoded| self.output_formats.contains(&encoded))
            && self.capture_formats.contains(&capture)
    }
}

/// The effective capability word of a `VIDIOC_QUERYCAP` answer, and the decoder test FFmpeg's
/// probe applies (`V4L2_CAP_VIDEO_M2M_MPLANE` 0x4000, or capture+output MPLANE 0x1000/0x2000
/// together; `V4L2_CAP_DEVICE_CAPS` 0x8000_0000 selects `device_caps`).
pub fn is_decoder_caps(effective_caps: u32) -> bool {
    effective_caps & 0x0000_4000 != 0 || effective_caps & 0x0000_3000 == 0x0000_3000
}

pub fn effective_caps(capabilities: u32, device_caps: u32) -> u32 {
    if capabilities & 0x8000_0000 != 0 {
        device_caps
    } else {
        capabilities
    }
}

/// Where one capture buffer is: queued in the driver, finished-and-leased to a presenter, or
/// free for the driver again. A leased buffer is never requeued (overwriting a picture on
/// screen is the one unforgivable decode bug), and a double release is a bug the ledger
/// reports instead of propagating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferState {
    Free,
    InDriver,
    Leased,
}

/// Queue accounting for the capture ring, pure so the state machine tests on any host. The
/// Linux session wraps it in a mutex and mirrors every transition with the matching ioctl
/// (`mark_queued` after a successful QBUF, `mark_leased` after DQBUF, `release` on lease
/// drop, after which the buffer is QBUF'd again).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureLedger {
    states: Vec<BufferState>,
}

impl CaptureLedger {
    pub fn new(count: usize) -> Self {
        Self {
            states: vec![BufferState::Free; count],
        }
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    pub fn state(&self, index: u32) -> Option<BufferState> {
        self.states.get(index as usize).copied()
    }

    pub fn count(&self, state: BufferState) -> usize {
        self.states
            .iter()
            .filter(|&&candidate| candidate == state)
            .count()
    }

    pub fn free_count(&self) -> usize {
        self.count(BufferState::Free)
    }

    pub fn in_driver_count(&self) -> usize {
        self.count(BufferState::InDriver)
    }

    pub fn leased_count(&self) -> usize {
        self.count(BufferState::Leased)
    }

    /// Marks a free buffer queued in the driver (after its QBUF succeeds).
    pub fn mark_queued(&mut self, index: u32) -> std::result::Result<(), BufferState> {
        self.transition(index, BufferState::Free, BufferState::InDriver)
    }

    /// Marks a driver-owned buffer leased (after its DQBUF succeeds).
    pub fn mark_leased(&mut self, index: u32) -> std::result::Result<(), BufferState> {
        self.transition(index, BufferState::InDriver, BufferState::Leased)
    }

    /// Frees a leased buffer (its lease dropped); the caller requeues it right after.
    pub fn release(&mut self, index: u32) -> std::result::Result<(), BufferState> {
        self.transition(index, BufferState::Leased, BufferState::Free)
    }

    /// Flush accounting ([`Session::flush`]): every buffer not leased to a shown picture
    /// goes back to `Free` for the caller to requeue after STREAMON; leased buffers keep
    /// their state (their leases still hold the picture, and their drops requeue them).
    /// Returns how many buffers were reset.
    pub fn reset_unleased(&mut self) -> usize {
        let mut reset = 0;
        for state in &mut self.states {
            if *state != BufferState::Leased {
                *state = BufferState::Free;
                reset += 1;
            }
        }
        reset
    }

    fn transition(
        &mut self,
        index: u32,
        from: BufferState,
        to: BufferState,
    ) -> std::result::Result<(), BufferState> {
        let slot = self
            .states
            .get_mut(index as usize)
            .ok_or(BufferState::Free)?;
        if *slot != from {
            return Err(*slot);
        }
        *slot = to;
        Ok(())
    }
}

/// What a dequeue does after [`CaptureLedger::mark_leased`] refuses the buffer it just
/// DQBUF'd: requeue it, or leave it out of the driver and fail visibly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkLeasedFailureAction {
    /// The buffer is `Free` — no lease owns it — so QBUF it back (which marks it queued)
    /// instead of permanently shrinking the driver's ring.
    Requeue,
    /// The buffer stays out of the driver: a `Leased` buffer belongs to a live lease
    /// (releasing/requeueing it would hand a still-displayed picture back to be
    /// overwritten), an `InDriver` refusal is an unreachable desync `mark_leased` should
    /// have accepted from, and `None` is out of range (already refused earlier).
    KeepOutOfDriver,
}

/// The [`MarkLeasedFailureAction`] for a buffer whose `mark_leased` just failed, given the
/// ledger state it is still in. Pure so the never-requeue-a-leased-buffer decision tests on
/// any host at the ledger level.
pub fn mark_leased_failure_action(state: Option<BufferState>) -> MarkLeasedFailureAction {
    match state {
        Some(BufferState::Free) => MarkLeasedFailureAction::Requeue,
        Some(BufferState::Leased | BufferState::InDriver) | None => {
            MarkLeasedFailureAction::KeepOutOfDriver
        }
    }
}

/// Lease-count transition when one [`OutputLease`] of a capture buffer drops: the count of
/// live leases for that buffer decrements (saturating), and the buffer is requeued to the
/// driver only when this was the last lease (`true`). A presenter that retains a dup lease
/// (`OutputLease::clone_ref`, the non-take `upload()` path) therefore cannot have the
/// buffer requeued under its bound texture by the original picture's drop.
pub fn lease_count_after_drop(count: u32) -> (u32, bool) {
    let remaining = count.saturating_sub(1);
    (remaining, remaining == 0)
}

/// The parameters one capture-format validation needs from the parser, normalised so `open`
/// never reaches into codec-specific shapes mid-ioctl: the H.264 constructor translates
/// `CodecParams`, the HEVC one translates `HevcParams`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionParams {
    pub codec: Codec,
    pub profile_control: Option<i32>,
    pub level_control: Option<i32>,
    pub coded_width: u32,
    pub coded_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub bit_depth_luma: u8,
    pub max_num_ref_frames: u32,
}

#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "the session is Linux-only; its parameter translation tests everywhere"
    )
)]
impl SessionParams {
    /// From H.264 parser parameters (`PictureInfo::params`).
    pub fn h264(params: &CodecParams) -> Result<Self> {
        if params.codec != Codec::H264 {
            return Err(V4l2DecodeError::BadParams(
                "H.264 parameters for an H.264 session",
            ));
        }
        if params.chroma_format_idc != 1 {
            return Err(V4l2DecodeError::BadParams(
                "only 4:2:0 H.264 opens a V4L2 session",
            ));
        }
        let constrained = params
            .h264
            .as_ref()
            .is_some_and(|h264| h264.constraint_set1_flag);
        Ok(Self {
            codec: Codec::H264,
            profile_control: h264_profile_control(params.profile_idc, constrained),
            level_control: h264_level_control(params.level_idc),
            coded_width: params.coded_width,
            coded_height: params.coded_height,
            display_width: params.display_width,
            display_height: params.display_height,
            bit_depth_luma: params.bit_depth_luma,
            max_num_ref_frames: params.max_num_ref_frames,
        })
    }

    /// From HEVC parser parameters (`HevcPictureInfo::params`).
    pub fn hevc(params: &HevcParams) -> Result<Self> {
        if params.chroma_format_idc != 1 || params.separate_colour_plane_flag {
            return Err(V4l2DecodeError::BadParams(
                "only 4:2:0 HEVC opens a V4L2 session",
            ));
        }
        let tier = &params.profile_tier_level;
        Ok(Self {
            codec: Codec::Hevc,
            profile_control: hevc_profile_control(tier.general_profile_idc),
            level_control: hevc_level_control(tier.general_level_idc),
            coded_width: params.coded_width,
            coded_height: params.coded_height,
            display_width: params.display_width,
            display_height: params.display_height,
            bit_depth_luma: params.bit_depth_luma_minus8.saturating_add(8),
            max_num_ref_frames: u32::from(
                params
                    .max_dec_pic_buffering_minus1
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or_default()
                    .saturating_add(1),
            ),
        })
    }

    fn validate(&self) -> Result<(u32, u32)> {
        let encoded = encoded_fourcc(self.codec).ok_or(V4l2DecodeError::BadParams(
            "only H.264 and HEVC open a V4L2 session",
        ))?;
        let capture = capture_fourcc(self.bit_depth_luma).ok_or(V4l2DecodeError::BadParams(
            "only 8- or 10-bit 4:2:0 opens a V4L2 session",
        ))?;
        if self.coded_width == 0 || self.coded_height == 0 {
            return Err(V4l2DecodeError::BadParams("coded size is zero"));
        }
        Ok((encoded, capture))
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd};
    use std::sync::Mutex;

    // ---- UAPI constants (linux/videodev2.h, linux/v4l2-controls.h) ----

    const BUF_TYPE_CAPTURE_MPLANE: u32 = 9;
    const BUF_TYPE_OUTPUT_MPLANE: u32 = 10;
    const MEMORY_MMAP: u32 = 1;
    const FIELD_NONE: u32 = 1;
    const CAP_STREAMING: u32 = 0x0400_0000;
    const V4L2_EVENT_SOURCE_CHANGE: u32 = 5;

    pub const CID_MPEG_VIDEO_H264_PROFILE: u32 = 0x0099_0900 + 363;
    pub const CID_MPEG_VIDEO_H264_LEVEL: u32 = 0x0099_0900 + 359;
    pub const CID_MPEG_VIDEO_HEVC_PROFILE: u32 = 0x0099_0900 + 615;
    pub const CID_MPEG_VIDEO_HEVC_LEVEL: u32 = 0x0099_0900 + 616;

    // ---- ioctl numbers: _IOC(dir, 'V', nr, size) on the generic encoding ----

    const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
        (dir << 30) | ((size as u32) << 16) | (0x56 << 8) | nr
    }
    const fn iowr(nr: u32, size: usize) -> u32 {
        ioc(3, nr, size)
    }

    // ---- structs (sizes asserted in the linux tests) ----

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Capability {
        driver: [u8; 16],
        card: [u8; 32],
        bus_info: [u8; 32],
        version: u32,
        capabilities: u32,
        device_caps: u32,
        reserved: [u32; 3],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Fmtdesc {
        index: u32,
        buf_type: u32,
        flags: u32,
        description: [u8; 32],
        pixelformat: u32,
        mbus_code: u32,
        reserved: [u32; 3],
    }

    /// `struct v4l2_plane_pix_format` is `__attribute__((packed))` in the header.
    #[repr(C, packed)]
    #[derive(Clone, Copy, Default)]
    struct PlanePixFormat {
        sizeimage: u32,
        bytesperline: u32,
        reserved: [u16; 6],
    }

    /// `struct v4l2_pix_format_mplane` is packed in the header.
    #[repr(C, packed)]
    #[derive(Clone, Copy, Default)]
    struct PixFormatMplane {
        width: u32,
        height: u32,
        pixelformat: u32,
        field: u32,
        colorspace: u32,
        plane_fmt: [PlanePixFormat; 8],
        num_planes: u8,
        flags: u8,
        ycbcr_enc: u8,
        quantization: u8,
        xfer_func: u8,
        reserved: [u8; 7],
    }

    /// `struct v4l2_format`: `type` plus the 200-byte union whose largest member the kernel
    /// sizes at 204 here (sizeof 208 overall); only `pix_mp` (192 bytes) is interpreted.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Format {
        buf_type: u32,
        pix_mp: PixFormatMplane,
        rest: [u8; 12],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Requestbuffers {
        count: u32,
        buf_type: u32,
        memory: u32,
        capabilities: u32,
        flags: u8,
        reserved: [u8; 3],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Timecode {
        code_type: u32,
        flags: u32,
        frames: u8,
        seconds: u8,
        minutes: u8,
        hours: u8,
        userbits: [u8; 4],
    }

    /// `struct v4l2_plane`; the `m` union (mem_offset/userptr/fd) is kept as its 8-byte
    /// 64-bit storage, with typed accessors. 64 bytes on 64-bit targets.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Plane {
        bytesused: u32,
        length: u32,
        m: u64,
        data_offset: u32,
        reserved: [u32; 11],
    }

    impl Plane {
        fn mem_offset(&self) -> u32 {
            self.m as u32
        }
        fn set_mem_offset(&mut self, offset: u32) {
            self.m = u64::from(offset);
        }
    }

    /// `struct v4l2_buffer` (88 bytes on 64-bit targets, timeval padding included).
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Buffer {
        index: u32,
        buf_type: u32,
        bytesused: u32,
        flags: u32,
        field: u32,
        timestamp: Timeval,
        timecode: Timecode,
        sequence: u32,
        memory: u32,
        m: u64,
        length: u32,
        reserved2: u32,
        request_fd: i32,
    }

    impl Buffer {
        fn set_planes(&mut self, planes: *mut Plane) {
            self.m = planes as u64;
        }
        fn timestamp_us(&self) -> i64 {
            self.timestamp
                .tv_sec
                .saturating_mul(1_000_000)
                .saturating_add(self.timestamp.tv_usec)
        }
        fn set_timestamp_us(&mut self, us: i64) {
            self.timestamp.tv_sec = us.div_euclid(1_000_000);
            self.timestamp.tv_usec = us.rem_euclid(1_000_000);
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Exportbuffer {
        buf_type: u32,
        index: u32,
        plane: u32,
        flags: u32,
        fd: i32,
        reserved: [u32; 11],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Control {
        id: u32,
        value: i32,
    }

    /// `struct v4l2_ext_control` is packed in the header; only the integer `value` at offset
    /// 12 is used, the rest of the pointer-sized union is padding here. Defined (and size
    /// asserted) for completeness; the session sets its two controls via `VIDIOC_S_CTRL`.
    #[repr(C, packed)]
    #[derive(Clone, Copy, Default)]
    struct ExtControl {
        id: u32,
        size: u32,
        reserved2: [u32; 1],
        value: i32,
        union_pad: [u8; 4],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct ExtControls {
        which: u32,
        count: u32,
        error_idx: u32,
        request_fd: i32,
        reserved: [u32; 1],
        controls: *mut ExtControl,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct EventSubscription {
        event_type: u32,
        id: u32,
        flags: u32,
        reserved: [u32; 5],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union EventPayload {
        src_change_changes: u32,
        align_u64: [u64; 8],
        data: [u8; 64],
    }

    impl Default for EventPayload {
        fn default() -> Self {
            Self { data: [0; 64] }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Event {
        event_type: u32,
        u: EventPayload,
        pending: u32,
        sequence: u32,
        timestamp: Timespec,
        id: u32,
        reserved: [u32; 8],
    }

    // The ioctl numbers this module issues (nr from linux/videodev2.h).
    const VIDIOC_QUERYCAP: u32 = ioc(2, 0, std::mem::size_of::<Capability>());
    const VIDIOC_ENUM_FMT: u32 = iowr(2, std::mem::size_of::<Fmtdesc>());
    const VIDIOC_G_FMT: u32 = iowr(4, std::mem::size_of::<Format>());
    const VIDIOC_S_FMT: u32 = iowr(5, std::mem::size_of::<Format>());
    const VIDIOC_REQBUFS: u32 = iowr(8, std::mem::size_of::<Requestbuffers>());
    const VIDIOC_QUERYBUF: u32 = iowr(9, std::mem::size_of::<Buffer>());
    const VIDIOC_QBUF: u32 = iowr(15, std::mem::size_of::<Buffer>());
    const VIDIOC_EXPBUF: u32 = iowr(16, std::mem::size_of::<Exportbuffer>());
    const VIDIOC_DQBUF: u32 = iowr(17, std::mem::size_of::<Buffer>());
    const VIDIOC_STREAMON: u32 = ioc(1, 18, 4);
    const VIDIOC_STREAMOFF: u32 = ioc(1, 19, 4);
    const VIDIOC_G_CTRL: u32 = iowr(27, std::mem::size_of::<Control>());
    const VIDIOC_S_CTRL: u32 = iowr(28, std::mem::size_of::<Control>());
    const VIDIOC_S_EXT_CTRLS: u32 = iowr(72, std::mem::size_of::<ExtControls>());
    const VIDIOC_DQEVENT: u32 = ioc(2, 89, std::mem::size_of::<Event>());
    const VIDIOC_SUBSCRIBE_EVENT: u32 = ioc(1, 90, std::mem::size_of::<EventSubscription>());

    // Sizes/offsets the kernel headers fix (linux test module asserts the rest).
    const _: () = {
        assert!(VIDIOC_QUERYCAP == 0x8068_5600);
        assert!(VIDIOC_ENUM_FMT == 0xC040_5602);
        assert!(VIDIOC_S_FMT == 0xC0D0_5605);
        assert!(VIDIOC_REQBUFS == 0xC014_5608);
        assert!(VIDIOC_QBUF == 0xC058_560F);
        assert!(VIDIOC_EXPBUF == 0xC040_5610);
        assert!(VIDIOC_DQBUF == 0xC058_5611);
        assert!(VIDIOC_STREAMON == 0x4004_5612);
        assert!(VIDIOC_G_CTRL == 0xC008_561B);
        assert!(VIDIOC_S_EXT_CTRLS == 0xC020_5648);
        assert!(VIDIOC_DQEVENT == 0x8088_5659);
        assert!(VIDIOC_SUBSCRIBE_EVENT == 0x4020_565A);
    };

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(-1)
    }

    /// Snapshots a `v4l2_pix_format_mplane` into the pure [`CaptureFormatSnapshot`] the
    /// S_FMT validation and dequeue source-change check compare.
    fn capture_format_snapshot(mp: &PixFormatMplane) -> CaptureFormatSnapshot {
        let num_planes = mp.num_planes;
        let mut planes = [(0, 0); 8];
        for (slot, plane_fmt) in planes
            .iter_mut()
            .zip(mp.plane_fmt.iter())
            .take(usize::from(num_planes.min(8)))
        {
            *slot = (plane_fmt.bytesperline, plane_fmt.sizeimage);
        }
        CaptureFormatSnapshot {
            width: mp.width,
            height: mp.height,
            pixelformat: mp.pixelformat,
            num_planes,
            planes,
        }
    }

    /// One ioctl; `arg` is a live kernel UAPI struct for the request's size class.
    ///
    /// # Safety
    /// `fd` must be an open V4L2 node and `arg` valid for `request` per the UAPI structs above.
    unsafe fn ioctl<T>(
        fd: BorrowedFd<'_>,
        request: u32,
        arg: *mut T,
        op: &'static str,
    ) -> Result<()> {
        // SAFETY: forwarded from the caller, who upholds the UAPI contract for `request`.
        let rc = unsafe { libc::ioctl(fd.as_raw_fd(), request as _, arg) };
        if rc == 0 {
            Ok(())
        } else {
            Err(V4l2DecodeError::Io(errno(), op))
        }
    }

    fn fourcc_name(code: u32) -> String {
        let bytes = code.to_le_bytes();
        if bytes
            .iter()
            .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
        {
            String::from_utf8_lossy(&bytes).trim_end().to_owned()
        } else {
            format!("{code:#010x}")
        }
    }

    fn short_text(bytes: &[u8]) -> String {
        let end = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
    }

    fn open_node(path: &str) -> Result<std::fs::File> {
        if !cfg!(target_pointer_width = "64") {
            return Err(V4l2DecodeError::BadParams(
                "the hand-defined V4L2 layouts in this module are 64-bit only",
            ));
        }
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
            .map_err(|error| match error.kind() {
                // A missing node is a probe answer, not a failure of the machine.
                std::io::ErrorKind::NotFound => {
                    V4l2DecodeError::Io(errno_of(&error), "open video node")
                }
                _ => V4l2DecodeError::Io(error.raw_os_error().unwrap_or(-1), "open video node"),
            })
    }

    fn errno_of(error: &std::io::Error) -> i32 {
        error.raw_os_error().unwrap_or(-1)
    }

    fn querycap(fd: BorrowedFd<'_>) -> Result<Capability> {
        let mut cap = Capability::default();
        // SAFETY: `cap` is a live v4l2_capability for VIDIOC_QUERYCAP on `fd`.
        unsafe { ioctl(fd, VIDIOC_QUERYCAP, &mut cap, "VIDIOC_QUERYCAP")? };
        Ok(cap)
    }

    fn enum_formats(fd: BorrowedFd<'_>, buf_type: u32) -> Vec<u32> {
        let mut formats = Vec::new();
        for index in 0..64u32 {
            let mut desc = Fmtdesc {
                index,
                buf_type,
                ..Default::default()
            };
            // SAFETY: `desc` is a live v4l2_fmtdesc for VIDIOC_ENUM_FMT on `fd`.
            if unsafe { ioctl(fd, VIDIOC_ENUM_FMT, &mut desc, "VIDIOC_ENUM_FMT") }.is_err() {
                break;
            }
            formats.push(desc.pixelformat);
        }
        formats
    }

    fn classify(fd: BorrowedFd<'_>, path: &str) -> Result<DeviceInfo> {
        let cap = querycap(fd)?;
        let caps = effective_caps(cap.capabilities, cap.device_caps);
        Ok(DeviceInfo {
            path: path.to_owned(),
            driver: short_text(&cap.driver),
            card: short_text(&cap.card),
            version: cap.version,
            effective_caps: caps,
            output_formats: enum_formats(fd, BUF_TYPE_OUTPUT_MPLANE),
            capture_formats: enum_formats(fd, BUF_TYPE_CAPTURE_MPLANE),
        })
    }

    /// Probes one `/dev/video*` node (QUERYCAP + ENUM_FMT on both queues, FFmpeg's order).
    pub fn probe_device(path: &str) -> Result<DeviceInfo> {
        let file = open_node(path)?;
        classify(file.as_fd(), path)
    }

    /// Every decoder node among `/dev/video*` offering `codec` decoded as `capture`.
    pub fn probe_all(codec: Codec, capture: u32) -> Vec<DeviceInfo> {
        video_device_paths_in(std::path::Path::new("/dev"))
            .into_iter()
            .filter_map(|path| probe_device(&path).ok())
            .filter(|info| info.offers(codec, capture))
            .collect()
    }

    /// The first node of [`probe_all`]'s walk, or the typed `Unsupported` naming the search.
    pub fn find_device(codec: Codec, capture: u32) -> Result<String> {
        match probe_all(codec, capture).into_iter().next() {
            Some(info) => Ok(info.path),
            None => unsupported(format!(
                "no V4L2 M2M decoder for {codec:?} -> fourcc {capture:#010x} among /dev/video*"
            )),
        }
    }

    struct OutputBuffer {
        ptr: usize,
        len: usize,
    }

    struct CaptureBuffer {
        mem_offsets: Vec<u32>,
        lengths: Vec<u32>,
        export_fds: Vec<i32>,
        layouts: Vec<PlaneLayout>,
    }

    #[derive(Default)]
    struct State {
        ledger: CaptureLedger,
        /// Live [`OutputLease`] count per capture buffer (see [`lease_count_after_drop`]):
        /// a buffer requeues only when its last lease drops.
        lease_counts: Vec<u32>,
        output_free: Vec<u32>,
        output_in_driver: Vec<bool>,
        capture_planes: Vec<Box<[Plane]>>,
        output_planes: Vec<Box<[Plane]>>,
    }

    impl Default for CaptureLedger {
        fn default() -> Self {
            Self::new(0)
        }
    }

    struct Inner {
        file: std::fs::File,
        path: String,
        generation: u64,
        params: SessionParams,
        capture: u32,
        capture_height: u32,
        /// The capture format the driver granted at open ([`validated_capture_format`]);
        /// checked via `VIDIOC_G_FMT` when `V4L2_EVENT_SOURCE_CHANGE` fires.
        expected_capture: CaptureFormatSnapshot,
        source_change_subscribed: bool,
        num_planes: usize,
        outputs: Vec<OutputBuffer>,
        captures: Vec<CaptureBuffer>,
        state: Mutex<State>,
        /// Serializes whole queue/dequeue operations (and lease-drop requeues) on the one fd.
        io_lock: Mutex<()>,
    }

    // SAFETY: `Inner` is only touched through `state`/`io_lock` after construction; the raw
    // mmap pointers are used under those locks, and the File's fd is thread-safe for ioctls.
    unsafe impl Send for Inner {}
    // SAFETY: see the `Send` note above.
    unsafe impl Sync for Inner {}

    impl Inner {
        fn fd(&self) -> BorrowedFd<'_> {
            self.file.as_fd()
        }

        fn subscribe_source_change(&self) -> bool {
            let mut sub = EventSubscription {
                event_type: V4L2_EVENT_SOURCE_CHANGE,
                ..Default::default()
            };
            // SAFETY: `sub` is a live v4l2_event_subscription for VIDIOC_SUBSCRIBE_EVENT on this fd.
            unsafe {
                ioctl(
                    self.fd(),
                    VIDIOC_SUBSCRIBE_EVENT,
                    &mut sub,
                    "VIDIOC_SUBSCRIBE_EVENT",
                )
            }
            .is_ok()
        }

        fn drain_source_change_events(&self) -> Result<bool> {
            let mut saw_source_change = false;
            loop {
                let mut event = Event::default();
                // SAFETY: `event` is a live v4l2_event for VIDIOC_DQEVENT on this fd.
                match unsafe { ioctl(self.fd(), VIDIOC_DQEVENT, &mut event, "VIDIOC_DQEVENT") } {
                    Ok(()) => {
                        if event.event_type == V4L2_EVENT_SOURCE_CHANGE {
                            saw_source_change = true;
                        }
                        if event.pending == 0 {
                            break;
                        }
                    }
                    Err(V4l2DecodeError::Io(code, _))
                        if code == libc::ENOENT || code == libc::EAGAIN =>
                    {
                        break;
                    }
                    Err(V4l2DecodeError::Io(code, _)) if code == libc::EINTR => continue,
                    Err(error) => return Err(error),
                }
            }
            Ok(saw_source_change)
        }

        fn check_capture_format(&self) -> Result<()> {
            let mut fmt = Format {
                buf_type: BUF_TYPE_CAPTURE_MPLANE,
                ..Default::default()
            };
            // SAFETY: `fmt` is a live v4l2_format for VIDIOC_G_FMT on this fd.
            unsafe { ioctl(self.fd(), VIDIOC_G_FMT, &mut fmt, "VIDIOC_G_FMT capture") }?;
            if capture_format_changed(
                &self.expected_capture,
                &capture_format_snapshot(&fmt.pix_mp),
            ) {
                return Err(V4l2DecodeError::SourceChanged);
            }
            Ok(())
        }

        fn stream(&self, buf_type: u32, on: bool) -> Result<()> {
            let request = if on {
                VIDIOC_STREAMON
            } else {
                VIDIOC_STREAMOFF
            };
            let op = if on {
                "VIDIOC_STREAMON"
            } else {
                "VIDIOC_STREAMOFF"
            };
            let mut queue_type = buf_type as i32;
            // SAFETY: `queue_type` is the int the STREAMON/OFF ioctls take.
            unsafe { ioctl(self.fd(), request, &mut queue_type, op) }
        }

        fn set_control(&self, id: u32, value: i32) {
            // Best effort by design: stateful drivers take profile/level from the SPS in the
            // bitstream (FFmpeg's v4l2m2m sets none either), and many expose no such control.
            // A refused hint must not refuse the session.
            let mut control = Control { id, value };
            // SAFETY: `control` is a live v4l2_control for VIDIOC_S_CTRL on this fd.
            let _ = unsafe { ioctl(self.fd(), VIDIOC_S_CTRL, &mut control, "VIDIOC_S_CTRL") };
        }

        fn s_fmt(
            &self,
            buf_type: u32,
            width: u32,
            height: u32,
            pixelformat: u32,
            num_planes: u8,
            sizeimage: u32,
        ) -> Result<PixFormatMplane> {
            let mut plane_fmt = [PlanePixFormat::default(); 8];
            plane_fmt[0].sizeimage = sizeimage;
            let mut format = Format {
                buf_type,
                pix_mp: PixFormatMplane {
                    width,
                    height,
                    pixelformat,
                    field: FIELD_NONE,
                    num_planes,
                    plane_fmt,
                    ..Default::default()
                },
                ..Default::default()
            };
            let op = if buf_type == BUF_TYPE_OUTPUT_MPLANE {
                "VIDIOC_S_FMT output"
            } else {
                "VIDIOC_S_FMT capture"
            };
            // SAFETY: `format` is a live v4l2_format for VIDIOC_S_FMT on this fd.
            unsafe { ioctl(self.fd(), VIDIOC_S_FMT, &mut format, op)? };
            Ok(format.pix_mp)
        }

        fn reqbufs(&self, buf_type: u32, count: u32, op: &'static str) -> Result<u32> {
            let mut request = Requestbuffers {
                count,
                buf_type,
                memory: MEMORY_MMAP,
                ..Default::default()
            };
            // SAFETY: `request` is a live v4l2_requestbuffers for VIDIOC_REQBUFS on this fd.
            unsafe { ioctl(self.fd(), VIDIOC_REQBUFS, &mut request, op)? };
            if request.count == 0 {
                return unsupported(format!("{op} granted no buffers"));
            }
            Ok(request.count)
        }

        fn querybuf(
            &self,
            buf_type: u32,
            index: u32,
            planes: &mut [Plane],
            op: &'static str,
        ) -> Result<()> {
            let mut buffer = Buffer {
                index,
                buf_type,
                memory: MEMORY_MMAP,
                length: planes.len() as u32,
                ..Default::default()
            };
            buffer.set_planes(planes.as_mut_ptr());
            // SAFETY: `buffer`/`planes` are live for VIDIOC_QUERYBUF on this fd.
            unsafe { ioctl(self.fd(), VIDIOC_QUERYBUF, &mut buffer, op) }
        }

        fn requeue_unleased_capture(&self, state: &mut State, index: u32) {
            if state.ledger.mark_leased(index).is_ok() {
                let _ = state.ledger.release(index);
                let _ = self.qbuf_capture(state, index);
            }
        }

        fn qbuf_capture(&self, state: &mut State, index: u32) -> Result<()> {
            let planes = &mut state.capture_planes[index as usize];
            for (plane, (offset, length)) in planes.iter_mut().zip(
                self.captures[index as usize]
                    .mem_offsets
                    .iter()
                    .zip(&self.captures[index as usize].lengths),
            ) {
                plane.bytesused = 0;
                plane.length = *length;
                plane.set_mem_offset(*offset);
            }
            let mut buffer = Buffer {
                index,
                buf_type: BUF_TYPE_CAPTURE_MPLANE,
                memory: MEMORY_MMAP,
                length: planes.len() as u32,
                ..Default::default()
            };
            buffer.set_planes(planes.as_mut_ptr());
            // SAFETY: `buffer`/`planes` are live for VIDIOC_QBUF on this fd.
            unsafe { ioctl(self.fd(), VIDIOC_QBUF, &mut buffer, "VIDIOC_QBUF capture") }?;
            state
                .ledger
                .mark_queued(index)
                .map_err(|_| V4l2DecodeError::Io(-1, "capture ledger"))?;
            Ok(())
        }

        fn qbuf_output(
            &self,
            state: &mut State,
            index: u32,
            bytesused: u32,
            timestamp_us: i64,
        ) -> Result<()> {
            let planes = &mut state.output_planes[index as usize];
            planes[0].bytesused = bytesused;
            let mut buffer = Buffer {
                index,
                buf_type: BUF_TYPE_OUTPUT_MPLANE,
                memory: MEMORY_MMAP,
                length: planes.len() as u32,
                ..Default::default()
            };
            buffer.set_planes(planes.as_mut_ptr());
            buffer.set_timestamp_us(timestamp_us);
            // SAFETY: `buffer`/`planes` are live for VIDIOC_QBUF on this fd.
            unsafe { ioctl(self.fd(), VIDIOC_QBUF, &mut buffer, "VIDIOC_QBUF output") }?;
            state.output_in_driver[index as usize] = true;
            Ok(())
        }

        /// Reclaims every finished OUTPUT buffer without blocking (`EAGAIN` ends the sweep).
        fn reclaim_outputs(&self, state: &mut State) -> Result<()> {
            loop {
                let mut planes = [Plane::default()];
                let mut buffer = Buffer {
                    buf_type: BUF_TYPE_OUTPUT_MPLANE,
                    memory: MEMORY_MMAP,
                    length: planes.len() as u32,
                    ..Default::default()
                };
                buffer.set_planes(planes.as_mut_ptr());
                // SAFETY: `buffer`/`planes` are live for VIDIOC_DQBUF on this fd (nonblocking).
                match unsafe { ioctl(self.fd(), VIDIOC_DQBUF, &mut buffer, "VIDIOC_DQBUF output") }
                {
                    Ok(()) => {
                        let index = buffer.index as usize;
                        if index < state.output_in_driver.len() && state.output_in_driver[index] {
                            state.output_in_driver[index] = false;
                            state.output_free.push(buffer.index);
                        }
                    }
                    Err(V4l2DecodeError::Io(code, _)) if code == libc::EAGAIN => {
                        return Ok(());
                    }
                    Err(V4l2DecodeError::Io(code, _)) if code == libc::EINTR => {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
        }

        /// Lease-drop path: frees the buffer in the ledger and hands it back to the driver,
        /// but only once its last lease has dropped (a retained dup lease keeps it out of
        /// the driver while its picture is bound in a texture).
        fn release_capture(&self, index: u32) {
            let _guard = self
                .io_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(count) = state.lease_counts.get_mut(index as usize) {
                let (remaining, last) = lease_count_after_drop(*count);
                *count = remaining;
                if !last {
                    return;
                }
            }
            if state.ledger.release(index).is_err() {
                return;
            }
            // Best effort: a failed requeue loses the buffer but cannot corrupt a picture,
            // and there is no caller left to report it to from `Drop`.
            let _ = self.qbuf_capture(&mut state, index);
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            // Stop both V4L2 streams before unmapping output buffers or closing exported FDs.
            let _ = self.stream(BUF_TYPE_CAPTURE_MPLANE, false);
            let _ = self.stream(BUF_TYPE_OUTPUT_MPLANE, false);
            for capture in &self.captures {
                for fd in &capture.export_fds {
                    if *fd >= 0 {
                        // SAFETY: `fd` is this inner's own VIDIOC_EXPBUF export.
                        unsafe { libc::close(*fd) };
                    }
                }
            }
            for output in &self.outputs {
                if output.ptr != 0 {
                    // SAFETY: `output.ptr` is this inner's own mmap of the output queue.
                    unsafe { libc::munmap(output.ptr as *mut _, output.len) };
                }
            }
        }
    }

    /// A presenter's lease on one decoded picture: owns a dup of the capture buffer's exported
    /// DMA-BUF fd per plane. While any lease of a buffer is alive the session never requeues
    /// that buffer, so a picture on screen cannot be overwritten; dropping the lease closes
    /// the dup and returns the buffer to the driver.
    pub struct OutputLease {
        inner: std::sync::Arc<Inner>,
        index: u32,
        planes: Vec<LeasePlane>,
        generation: u64,
        timestamp_us: i64,
    }

    impl OutputLease {
        /// The generation of the session that decoded this picture.
        pub fn generation(&self) -> u64 {
            self.generation
        }

        /// The driver timestamp of the capture buffer, microseconds: the OUTPUT buffer's
        /// timestamp as propagated by the driver (FFmpeg's v4l2 timestamp passthrough).
        pub fn timestamp_us(&self) -> i64 {
            self.timestamp_us
        }

        /// Coded and display size of the picture.
        pub fn coded_size(&self) -> (u32, u32) {
            (
                self.inner.params.coded_width,
                self.inner.params.coded_height,
            )
        }

        pub fn display_size(&self) -> (u32, u32) {
            (
                self.inner.params.display_width,
                self.inner.params.display_height,
            )
        }

        /// The capture fourcc (NV12 or P010) the pixels are in.
        pub fn capture_fourcc(&self) -> u32 {
            self.inner.capture
        }

        /// The leased planes: one dup'd DMA-BUF fd per capture plane, with layout.
        pub fn planes(&self) -> &[LeasePlane] {
            &self.planes
        }

        /// The first plane's fd (the common one-plane NV12/P010 case).
        pub fn fd(&self) -> Option<std::os::unix::io::RawFd> {
            self.planes.first().map(|plane| plane.fd)
        }

        /// The importer's two layers for this picture (see [`dmabuf_layers`]).
        pub fn dmabuf_layers(&self) -> Option<[DmabufLayer; 2]> {
            let layouts: Vec<PlaneLayout> = self.planes.iter().map(|plane| plane.layout).collect();
            dmabuf_layers(self.inner.capture, &layouts, self.inner.capture_height)
        }

        /// The importer's descriptor for this picture (see [`dmabuf_descriptor`]): the
        /// dup'd fds stay this lease's, so the descriptor is only valid while it lives.
        pub fn descriptor(&self) -> Option<crate::dmabuf::Descriptor> {
            let planes: Vec<(i32, PlaneLayout)> = self
                .planes
                .iter()
                .map(|plane| (plane.fd, plane.layout))
                .collect();
            let (width, height) = self.coded_size();
            dmabuf_descriptor(
                self.inner.capture,
                &planes,
                width,
                height,
                self.inner.capture_height,
            )
        }

        /// A second lease on the same capture buffer: dup'd plane fds, registered in the
        /// session's lease count so the buffer requeues only after BOTH leases drop (see
        /// [`lease_count_after_drop`]). For a presenter that borrows a picture
        /// (`upload()`, not `upload_take`) and must keep the buffer out of the driver
        /// while its texture is bound. `None` when a dup fails (the partial dup is
        /// closed and no count is registered).
        pub fn clone_ref(&self) -> Option<Self> {
            // Hold io_lock across dup + count increment (same order as
            // release_capture): without it a concurrent last-lease drop could
            // requeue the buffer between dup and increment, defeating retention.
            let _io_guard = self
                .inner
                .io_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut planes: Vec<LeasePlane> = Vec::with_capacity(self.planes.len());
            for plane in &self.planes {
                // SAFETY: `plane.fd` is this lease's own dup'd DMA-BUF fd.
                let dup = unsafe { libc::dup(plane.fd) };
                if dup < 0 {
                    for leased in &planes {
                        // SAFETY: dup made just above for this clone.
                        unsafe { libc::close(leased.fd) };
                    }
                    return None;
                }
                planes.push(LeasePlane {
                    fd: dup,
                    layout: plane.layout,
                });
            }
            {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match state.lease_counts.get_mut(self.index as usize) {
                    Some(count) => *count = count.saturating_add(1),
                    None => {
                        for leased in &planes {
                            // SAFETY: dup made just above for this clone.
                            unsafe { libc::close(leased.fd) };
                        }
                        return None;
                    }
                }
            }
            Some(Self {
                inner: std::sync::Arc::clone(&self.inner),
                index: self.index,
                planes,
                generation: self.generation,
                timestamp_us: self.timestamp_us,
            })
        }
    }

    impl Drop for OutputLease {
        fn drop(&mut self) {
            for plane in &self.planes {
                if plane.fd >= 0 {
                    // SAFETY: `plane.fd` is this lease's own dup.
                    unsafe { libc::close(plane.fd) };
                }
            }
            self.inner.release_capture(self.index);
        }
    }

    impl fmt::Debug for OutputLease {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("V4l2OutputLease")
                .field("buffer", &self.index)
                .field("generation", &self.generation)
                .field("timestamp_us", &self.timestamp_us)
                .field("planes", &self.planes.len())
                .finish()
        }
    }

    /// One leased plane: an owned (dup'd) DMA-BUF fd plus its layout in the picture. The fd
    /// is closed when the lease drops; do not close it through this accessor.
    #[derive(Debug)]
    pub struct LeasePlane {
        pub fd: std::os::unix::io::RawFd,
        pub layout: PlaneLayout,
    }

    /// One decoded picture: its lease. (No DPB slot: the driver owns references.)
    #[derive(Debug)]
    pub struct DecodedPicture {
        pub lease: OutputLease,
    }

    /// A stateful V4L2 M2M decode session. Methods take `&self` (interior locking serializes
    /// the fd), so one session can be shared between the decode thread and lease drops on the
    /// presenter thread.
    pub struct Session {
        inner: std::sync::Arc<Inner>,
    }

    impl Session {
        /// Opens `path` for H.264 `params` (see module docs for the open sequence).
        pub fn open_h264(path: &str, params: &CodecParams) -> Result<Self> {
            Self::open(path, SessionParams::h264(params)?)
        }

        /// Opens `path` for HEVC `params`.
        pub fn open_hevc(path: &str, params: &HevcParams) -> Result<Self> {
            Self::open(path, SessionParams::hevc(params)?)
        }

        /// Opens the first decoder node offering `params` (`find_device` over /dev/video0..16).
        pub fn open_first(params: SessionParams) -> Result<Self> {
            let (encoded, capture) = params.validate()?;
            let _ = encoded;
            let path = find_device(params.codec, capture)?;
            Self::open(&path, params)
        }

        /// Opens `path` (any node; classified and format-checked here) for `params`.
        pub fn open(path: &str, params: SessionParams) -> Result<Self> {
            let (encoded, capture) = params.validate()?;
            let file = open_node(path)?;
            let fd = file.as_fd();
            let info = classify(fd, path)?;
            if !info.is_decoder() {
                return unsupported(format!(
                    "{path} ({} cards {} caps {:#x}) is not an M2M decoder node",
                    info.driver, info.card, info.effective_caps
                ));
            }
            if !info.output_formats.contains(&encoded) {
                return unsupported(format!(
                    "{path} offers no {} output format (has {:#x?})",
                    fourcc_name(encoded),
                    info.output_formats
                ));
            }
            if !info.capture_formats.contains(&capture) {
                return unsupported(format!(
                    "{path} offers no {} capture format (has {:#x?})",
                    fourcc_name(capture),
                    info.capture_formats
                ));
            }
            if info.effective_caps & CAP_STREAMING == 0 {
                return unsupported(format!("{path} has no streaming capability"));
            }

            // Preset the coded size on both queues before streaming (FFmpeg's trick): the
            // driver's first source-change then matches what the capture queue already has.
            let (coded_width, coded_height, max_refs) = (
                params.coded_width,
                params.coded_height,
                params.max_num_ref_frames,
            );
            let mut inner = Inner {
                file,
                path: path.to_owned(),
                generation: next_session_generation(),
                capture_height: coded_height,
                expected_capture: CaptureFormatSnapshot::default(),
                source_change_subscribed: false,
                params,
                capture,
                num_planes: 1,
                outputs: Vec::new(),
                captures: Vec::new(),
                state: Mutex::new(State::default()),
                io_lock: Mutex::new(()),
            };
            inner.source_change_subscribed = inner.subscribe_source_change();

            let sizeimage = (u64::from(coded_width) * u64::from(coded_height) * 2)
                .clamp(1 << 16, 64 << 20) as u32;
            inner.s_fmt(
                BUF_TYPE_OUTPUT_MPLANE,
                coded_width,
                coded_height,
                encoded,
                1,
                sizeimage,
            )?;
            let output_count = inner.reqbufs(
                BUF_TYPE_OUTPUT_MPLANE,
                OUTPUT_BUFFERS_REQUESTED,
                "REQBUFS output",
            )?;

            let capture_fmt = inner.s_fmt(
                BUF_TYPE_CAPTURE_MPLANE,
                coded_width,
                coded_height,
                capture,
                1,
                0,
            )?;
            // The driver may adjust S_FMT; latch the returned format, refusing visibly
            // unless it is the requested pixelformat at a non-zero size with a 1- or
            // 2-plane layout whose planes carry a size.
            let expected =
                validated_capture_format(capture, capture_format_snapshot(&capture_fmt))?;
            let (cap_width, cap_height, num_planes) = (
                expected.width,
                expected.height,
                usize::from(expected.num_planes),
            );
            inner.expected_capture = expected;
            inner.capture_height = cap_height;
            inner.num_planes = num_planes;
            let capture_count = inner.reqbufs(
                BUF_TYPE_CAPTURE_MPLANE,
                capture_buffer_count(max_refs),
                "REQBUFS capture",
            )?;

            // Profile/level hints (best effort, see set_control).
            match inner.params.codec {
                Codec::H264 => {
                    if let Some(value) = inner.params.profile_control {
                        inner.set_control(CID_MPEG_VIDEO_H264_PROFILE, value);
                    }
                    if let Some(value) = inner.params.level_control {
                        inner.set_control(CID_MPEG_VIDEO_H264_LEVEL, value);
                    }
                }
                Codec::Hevc => {
                    if let Some(value) = inner.params.profile_control {
                        inner.set_control(CID_MPEG_VIDEO_HEVC_PROFILE, value);
                    }
                    if let Some(value) = inner.params.level_control {
                        inner.set_control(CID_MPEG_VIDEO_HEVC_LEVEL, value);
                    }
                }
                Codec::Av1 => {}
            }

            let mut state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.capture_planes = (0..capture_count)
                .map(|_| vec![Plane::default(); num_planes].into_boxed_slice())
                .collect();
            state.output_planes = (0..output_count)
                .map(|_| vec![Plane::default(); 1].into_boxed_slice())
                .collect();
            state.output_in_driver = vec![false; output_count as usize];
            state.output_free = (0..output_count).collect();
            state.ledger = CaptureLedger::new(capture_count as usize);
            state.lease_counts = vec![0; capture_count as usize];

            // Output buffers are mmap'd for the AU copy; capture buffers are only exported.
            // Each buffer is registered in `inner` as soon as it exists, so every `?` /
            // early return below drops `inner` and its `Drop` munmaps/closes whatever was
            // already mapped/exported instead of leaking it from a local Vec.
            for index in 0..output_count {
                let planes = &mut state.output_planes[index as usize];
                inner.querybuf(BUF_TYPE_OUTPUT_MPLANE, index, planes, "QUERYBUF output")?;
                let (offset, length) = (planes[0].mem_offset(), planes[0].length as usize);
                let ptr = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        length,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_SHARED,
                        inner.file.as_raw_fd(),
                        offset as libc::off_t,
                    )
                };
                if ptr == libc::MAP_FAILED {
                    return Err(V4l2DecodeError::Io(errno(), "mmap output buffer"));
                }
                inner.outputs.push(OutputBuffer {
                    ptr: ptr as usize,
                    len: length,
                });
            }

            for index in 0..capture_count {
                let planes = &mut state.capture_planes[index as usize];
                inner.querybuf(BUF_TYPE_CAPTURE_MPLANE, index, planes, "QUERYBUF capture")?;
                let mem_offsets: Vec<u32> = planes.iter().map(Plane::mem_offset).collect();
                let lengths: Vec<u32> = planes.iter().map(|plane| plane.length).collect();
                let stride = |plane: usize| -> u32 {
                    let from_format = capture_fmt.plane_fmt[plane].bytesperline;
                    if from_format != 0 {
                        return from_format;
                    }
                    // Semi-planar fallback: luma is `width` samples/row, chroma the same row;
                    // P010 samples are 2 bytes. Multi-plane queues report real strides.
                    if capture == PIX_FMT_P010 {
                        cap_width.saturating_mul(2)
                    } else {
                        cap_width
                    }
                };
                let layouts = (0..num_planes)
                    .map(|plane| PlaneLayout {
                        offset: 0,
                        stride: stride(plane),
                        size: lengths[plane],
                    })
                    .collect();
                // Registered (with an empty fd list) BEFORE any plane is exported, and
                // each exported fd is pushed straight into it: an EXPBUF failure on any
                // plane then drops `inner`, whose `Drop` closes every fd pushed so far
                // for this and all earlier buffers.
                inner.captures.push(CaptureBuffer {
                    mem_offsets,
                    lengths,
                    export_fds: Vec::with_capacity(num_planes),
                    layouts,
                });
                let capture_slot = inner.captures.len() - 1;
                for plane_index in 0..num_planes {
                    let mut export = Exportbuffer {
                        buf_type: BUF_TYPE_CAPTURE_MPLANE,
                        index,
                        plane: plane_index as u32,
                        flags: libc::O_CLOEXEC as u32,
                        ..Default::default()
                    };
                    // SAFETY: `export` is a live v4l2_exportbuffer for VIDIOC_EXPBUF here.
                    unsafe {
                        ioctl(
                            inner.fd(),
                            VIDIOC_EXPBUF,
                            &mut export,
                            "VIDIOC_EXPBUF capture",
                        )?
                    };
                    if export.fd < 0 {
                        return unsupported(format!(
                            "VIDIOC_EXPBUF on {path} buffer {index} gave no fd"
                        ));
                    }
                    inner.captures[capture_slot].export_fds.push(export.fd);
                }
            }

            inner.stream(BUF_TYPE_CAPTURE_MPLANE, true)?;
            inner.stream(BUF_TYPE_OUTPUT_MPLANE, true)?;
            for index in 0..capture_count {
                inner.qbuf_capture(&mut state, index)?;
            }
            drop(state);

            Ok(Self {
                inner: std::sync::Arc::new(inner),
            })
        }

        pub fn generation(&self) -> u64 {
            self.inner.generation
        }

        pub fn path(&self) -> &str {
            &self.inner.path
        }

        pub fn coded_size(&self) -> (u32, u32) {
            (
                self.inner.params.coded_width,
                self.inner.params.coded_height,
            )
        }

        pub fn capture_fourcc(&self) -> u32 {
            self.inner.capture
        }

        /// Queues one access unit (Annex B bytes, as the parser produced them) on the OUTPUT
        /// queue, stamped `timestamp_us` (microseconds; the driver propagates it to the
        /// capture buffer's timestamp, FFmpeg's passthrough). Reclaims finished OUTPUT
        /// buffers first; `PipelineFull` when none is free, `AuTooLarge` when the AU does
        /// not fit the buffer the driver granted — both visible, never a silent truncation.
        pub fn queue_picture(&self, au: &[u8], timestamp_us: i64) -> Result<()> {
            if au.is_empty() {
                // `bytesused = 0` on an OUTPUT QBUF means the whole plane, not an empty
                // AU, so an empty AU is refused instead of queued as a full buffer.
                return Err(V4l2DecodeError::BadParams("empty access unit"));
            }
            let _guard = self
                .inner
                .io_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.inner.reclaim_outputs(&mut state)?;
            let Some(index) = state.output_free.pop() else {
                return Err(V4l2DecodeError::PipelineFull);
            };
            let output = &self.inner.outputs[index as usize];
            if au.len() > output.len {
                state.output_free.push(index);
                return Err(V4l2DecodeError::AuTooLarge {
                    needed: au.len(),
                    capacity: output.len,
                });
            }
            if !au.is_empty() {
                // SAFETY: `output.ptr..ptr+len` is this session's mmap, `au` fits by the check.
                unsafe {
                    std::ptr::copy_nonoverlapping(au.as_ptr(), output.ptr as *mut u8, au.len())
                };
            }
            // On QBUF error the buffer never entered the driver, so the popped index goes
            // back to the free pool (like `AuTooLarge` above) instead of being lost.
            match self
                .inner
                .qbuf_output(&mut state, index, au.len() as u32, timestamp_us)
            {
                Ok(()) => Ok(()),
                Err(error) => {
                    state.output_free.push(index);
                    Err(error)
                }
            }
        }

        /// Flushes the decoder: STREAMOFF both queues (in-flight decode is discarded),
        /// resets the queue accounting for every buffer not leased to a shown picture,
        /// STREAMONs again and requeues those capture buffers. Leased buffers stay leased
        /// (their pictures are on screen) and requeue on lease drop as usual. A parameter
        /// change at the same capture format flushes this way; a capture-format change
        /// does not (see [`V4l2DecodeError::SourceChanged`]).
        pub fn flush(&self) -> Result<()> {
            let _guard = self
                .inner
                .io_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.inner.stream(BUF_TYPE_CAPTURE_MPLANE, false)?;
            self.inner.stream(BUF_TYPE_OUTPUT_MPLANE, false)?;
            state.ledger.reset_unleased();
            state
                .output_in_driver
                .iter_mut()
                .for_each(|in_driver| *in_driver = false);
            state.output_free = (0..state.output_in_driver.len() as u32).collect();
            self.inner.stream(BUF_TYPE_CAPTURE_MPLANE, true)?;
            self.inner.stream(BUF_TYPE_OUTPUT_MPLANE, true)?;
            for index in 0..self.inner.captures.len() as u32 {
                if state.ledger.state(index) == Some(BufferState::Free) {
                    self.inner.qbuf_capture(&mut state, index)?;
                }
            }
            Ok(())
        }

        /// Waits up to [`PICTURE_WAIT_MS`] for a finished capture buffer and leases it.
        /// `PipelineFull` when every capture buffer is leased (nothing is in the driver),
        /// `Timeout` when the driver produced nothing in time.
        pub fn next_picture(&self) -> Result<DecodedPicture> {
            self.dequeue(PICTURE_WAIT_MS)
        }

        /// Non-blocking form of [`Session::next_picture`] for the asynchronous pipeline
        /// submit: `Ok(None)` when no capture buffer has finished yet (or every one is
        /// leased), so the caller drains what is ready after each queued access unit
        /// instead of blocking the decoder thread through the reorder delay.
        pub fn try_next_picture(&self) -> Result<Option<DecodedPicture>> {
            self.wait_next_picture(0)
        }

        /// Waits up to `timeout_ms` for a finished capture buffer and leases it, returning
        /// `Ok(None)` when no picture finished in time or every capture buffer is leased.
        pub fn wait_next_picture(&self, timeout_ms: i32) -> Result<Option<DecodedPicture>> {
            match self.dequeue(timeout_ms.max(0)) {
                Ok(picture) => Ok(Some(picture)),
                Err(V4l2DecodeError::Timeout | V4l2DecodeError::PipelineFull) => Ok(None),
                Err(error) => Err(error),
            }
        }

        fn dequeue(&self, timeout_ms: i32) -> Result<DecodedPicture> {
            let deadline = (timeout_ms > 0).then(|| {
                std::time::Instant::now()
                    + std::time::Duration::from_millis(u64::from(timeout_ms as u32))
            });
            // Capture negotiation accepts only one or two memory planes.
            let mut storage = [Plane::default(); 2];
            let planes = &mut storage[..self.inner.num_planes];

            loop {
                {
                    let state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if state.ledger.in_driver_count() == 0 {
                        return Err(V4l2DecodeError::PipelineFull);
                    }
                }

                let Some(wait_ms) =
                    remaining_poll_ms(deadline, std::time::Instant::now(), timeout_ms)
                else {
                    return Err(V4l2DecodeError::Timeout);
                };

                let mut pfd = libc::pollfd {
                    fd: self.inner.fd().as_raw_fd(),
                    events: libc::POLLIN | libc::POLLPRI,
                    revents: 0,
                };
                // SAFETY: `pfd` is a live pollfd for this session's fd. Never hold `io_lock` or
                // `state` across `poll(2)` so presenter lease drops can requeue capture buffers
                // concurrently without stalling or deadlocking for up to 5 seconds.
                let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
                if rc < 0 {
                    let err = errno();
                    if err == libc::EINTR {
                        if timeout_ms == 0 {
                            return Err(V4l2DecodeError::Timeout);
                        }
                        continue;
                    }
                    return Err(V4l2DecodeError::Io(err, "poll capture queue"));
                }
                if rc == 0 {
                    return Err(V4l2DecodeError::Timeout);
                }
                if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    return Err(V4l2DecodeError::Io(libc::EIO, "poll capture queue"));
                }

                let _guard = self
                    .inner
                    .io_lock
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if state.ledger.in_driver_count() == 0 {
                    return Err(V4l2DecodeError::PipelineFull);
                }

                if pfd.revents & libc::POLLPRI != 0
                    && self.inner.source_change_subscribed
                    && self.inner.drain_source_change_events()?
                {
                    self.inner.check_capture_format()?;
                }

                if pfd.revents & libc::POLLIN == 0 {
                    if timeout_ms == 0 {
                        return Err(V4l2DecodeError::Timeout);
                    }
                    continue;
                }

                planes.fill(Plane::default());
                let mut buffer = Buffer {
                    buf_type: BUF_TYPE_CAPTURE_MPLANE,
                    memory: MEMORY_MMAP,
                    length: planes.len() as u32,
                    ..Default::default()
                };
                buffer.set_planes(planes.as_mut_ptr());
                // SAFETY: `buffer`/`planes` are live for VIDIOC_DQBUF on this fd.
                match unsafe {
                    ioctl(
                        self.inner.fd(),
                        VIDIOC_DQBUF,
                        &mut buffer,
                        "VIDIOC_DQBUF capture",
                    )
                } {
                    Ok(()) => {}
                    Err(V4l2DecodeError::Io(code, _)) if code == libc::EAGAIN => {
                        if timeout_ms == 0 {
                            return Err(V4l2DecodeError::Timeout);
                        }
                        continue;
                    }
                    Err(V4l2DecodeError::Io(code, _)) if code == libc::EPIPE => {
                        self.inner.check_capture_format()?;
                        return Err(V4l2DecodeError::Io(code, "VIDIOC_DQBUF capture"));
                    }
                    Err(error) => return Err(error),
                }
                let index = buffer.index;
                if index as usize >= self.inner.captures.len() {
                    // `qbuf_capture` cannot requeue this buffer: it indexes
                    // `captures`/`capture_planes` by `index`, which the driver just handed
                    // us out of range (calling it would panic). Best-effort raw QBUF of the
                    // dequeued buffer itself instead, so the driver's ring does not shrink;
                    // the error below still drops the session to the FFmpeg fallback.
                    for plane in planes.iter_mut() {
                        plane.bytesused = 0;
                    }
                    // SAFETY: `buffer`/`planes` are live for VIDIOC_QBUF on this fd.
                    let _ = unsafe {
                        ioctl(
                            self.inner.fd(),
                            VIDIOC_QBUF,
                            &mut buffer,
                            "VIDIOC_QBUF capture",
                        )
                    };
                    return Err(V4l2DecodeError::Io(
                        libc::EIO,
                        "capture buffer index out of range",
                    ));
                }
                if buffer.flags & BUF_FLAG_ERROR != 0 {
                    // V4L2_BUF_FLAG_ERROR: hand the buffer straight back and fail visibly.
                    self.inner.requeue_unleased_capture(&mut state, index);
                    return Err(V4l2DecodeError::Io(libc::EIO, "capture buffer error flag"));
                }
                if is_empty_last_capture_buffer(
                    buffer.flags,
                    planes.iter().map(|plane| plane.bytesused),
                ) {
                    self.inner.requeue_unleased_capture(&mut state, index);
                    self.inner.check_capture_format()?;
                    if timeout_ms == 0 {
                        return Err(V4l2DecodeError::Timeout);
                    }
                    continue;
                }
                if state.ledger.mark_leased(index).is_err() {
                    // The buffer was DQBUF'd out of the driver but the ledger refused the
                    // lease. Only a `Free` buffer (no live lease owns it) is requeued
                    // best-effort so the driver's ring does not shrink. A `Leased` buffer is
                    // never released or requeued here: its live lease keeps owning the
                    // picture, and handing it back would let the driver overwrite a frame
                    // still on screen. Either way the failure is visible to the caller.
                    if mark_leased_failure_action(state.ledger.state(index))
                        == MarkLeasedFailureAction::Requeue
                    {
                        let _ = self.inner.qbuf_capture(&mut state, index);
                    }
                    return Err(V4l2DecodeError::Io(-1, "capture ledger"));
                }

                let mut lease_planes: Vec<LeasePlane> =
                    Vec::with_capacity(self.inner.captures[index as usize].export_fds.len());
                for ((plane_fd, base_layout), dq_plane) in self.inner.captures[index as usize]
                    .export_fds
                    .iter()
                    .zip(&self.inner.captures[index as usize].layouts)
                    .zip(planes.iter())
                {
                    let Some(layout) = lease_plane_layout(*base_layout, dq_plane.data_offset)
                    else {
                        for leased in &lease_planes {
                            // SAFETY: dup made just above for this lease.
                            unsafe { libc::close(leased.fd) };
                        }
                        let _ = state.ledger.release(index);
                        let _ = self.inner.qbuf_capture(&mut state, index);
                        return Err(V4l2DecodeError::Io(
                            libc::EIO,
                            "capture plane data_offset out of range",
                        ));
                    };
                    // SAFETY: `plane_fd` is this session's own exported DMA-BUF fd.
                    let dup = unsafe { libc::dup(*plane_fd) };
                    if dup < 0 {
                        for leased in &lease_planes {
                            // SAFETY: dup made just above for this lease.
                            unsafe { libc::close(leased.fd) };
                        }
                        // Requeue before returning (mirroring the error-flag path above):
                        // the buffer was DQBUF'd out of the driver, and releasing the ledger
                        // slot without QBUF would shrink the ring permanently.
                        let _ = state.ledger.release(index);
                        let _ = self.inner.qbuf_capture(&mut state, index);
                        return Err(V4l2DecodeError::Io(errno(), "dup exported fd"));
                    }
                    lease_planes.push(LeasePlane { fd: dup, layout });
                }
                // The lease being handed out is this buffer's first live lease.
                if let Some(count) = state.lease_counts.get_mut(index as usize) {
                    *count = count.saturating_add(1);
                }

                return Ok(DecodedPicture {
                    lease: OutputLease {
                        inner: std::sync::Arc::clone(&self.inner),
                        index,
                        planes: lease_planes,
                        generation: self.inner.generation,
                        timestamp_us: buffer.timestamp_us(),
                    },
                });
            }
        }
    }

    impl fmt::Debug for Session {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("V4l2Session")
                .field("path", &self.inner.path)
                .field("generation", &self.inner.generation)
                .field("codec", &self.inner.params.codec)
                .finish()
        }
    }

    #[cfg(all(test, target_pointer_width = "64"))]
    mod abi_tests {
        use super::*;
        use std::mem::{offset_of, size_of};

        #[test]
        fn uapi_struct_sizes_match_linux_videodev2_h() {
            assert_eq!(size_of::<Capability>(), 104);
            assert_eq!(size_of::<Fmtdesc>(), 64);
            assert_eq!(size_of::<PlanePixFormat>(), 20);
            assert_eq!(size_of::<PixFormatMplane>(), 192);
            assert_eq!(size_of::<Format>(), 208);
            assert_eq!(size_of::<Requestbuffers>(), 20);
            assert_eq!(size_of::<Plane>(), 64);
            assert_eq!(size_of::<Buffer>(), 88);
            assert_eq!(size_of::<Exportbuffer>(), 64);
            assert_eq!(size_of::<Control>(), 8);
            assert_eq!(size_of::<ExtControl>(), 20);
            assert_eq!(size_of::<ExtControls>(), 32);
            assert_eq!(size_of::<Timecode>(), 16);
            assert_eq!(size_of::<EventSubscription>(), 32);
            assert_eq!(size_of::<Event>(), 136);
        }

        #[test]
        fn uapi_field_offsets_match_linux_videodev2_h() {
            assert_eq!(offset_of!(Buffer, timestamp), 24);
            assert_eq!(offset_of!(Buffer, timecode), 40);
            assert_eq!(offset_of!(Buffer, sequence), 56);
            assert_eq!(offset_of!(Buffer, memory), 60);
            assert_eq!(offset_of!(Buffer, m), 64);
            assert_eq!(offset_of!(Buffer, length), 72);
            assert_eq!(offset_of!(Plane, m), 8);
            assert_eq!(offset_of!(Plane, data_offset), 16);
            assert_eq!(offset_of!(PixFormatMplane, num_planes), 180);
            assert_eq!(offset_of!(ExtControls, controls), 24);
            assert_eq!(offset_of!(Exportbuffer, fd), 16);
            assert_eq!(offset_of!(Event, u), 8);
            assert_eq!(offset_of!(Event, pending), 72);
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{
    DecodedPicture, LeasePlane, OutputLease, Session, find_device, probe_all, probe_device,
};

#[cfg(test)]
#[path = "v4l2_decode_tests.rs"]
mod tests;
