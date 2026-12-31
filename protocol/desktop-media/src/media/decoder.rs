//! FFmpeg `VideoDecoder` lifecycle: hardware format negotiation, context creation, flushing,
//! reopening, and teardown.

use std::ffi::{c_int, CStr};
use std::ptr;

use nightjar_core::video::FrameBytes;

#[cfg(target_os = "linux")]
use crate::stream::stage_times::Stages;

#[cfg(windows)]
use super::d3d11;
#[cfg(target_os = "linux")]
use super::decoder_io::stage_summary;
use super::error;
use super::ffi::*;
use super::frame::{Frame, FramePool};
use super::hardware::{decoder_extra_hw_frames, first_opened, Codec, Hardware, Pictures};
use super::sw_av1::SwAv1;
use super::sw_h264::SwH264;
use super::sw_hevc::SwHevc;
// Linux and macOS (unix): VAAPI render node path helper and node kind.
#[cfg(unix)]
use super::hardware::{vaapi_node_path, VaapiNode};

pub(super) struct Format {
    pub(super) hardware: AVPixelFormat,
    required: bool,
    /// `select_format` found no way to decode the stream with `hardware` and gave FFmpeg a
    /// software format instead (`VideoDecoder::refused`).
    pub(super) software: std::cell::Cell<bool>,
    /// D3D11VA: make the decoder's textures readable by shaders (`stream::direct`).
    #[cfg(windows)]
    pub(super) bind_textures: bool,
    /// Vulkan video: the pictures the device was checked for, whose two-plane format the frames
    /// context is made in (`vulkan_video::frames_context`).
    // Linux and macOS (unix): Vulkan video frame-context parameters.
    #[cfg(unix)]
    vulkan: Option<Pictures>,
}

unsafe extern "C" fn select_format(
    context: *mut AVCodecContext,
    formats: *const AVPixelFormat,
) -> AVPixelFormat {
    // SAFETY: FFmpeg passes valid `context` (with our `Format` in `opaque`) and `AV_PIX_FMT_NONE`-terminated `formats`.
    unsafe {
        let wanted = &*((*context).opaque.cast::<Format>());
        let mut next = formats;
        while *next != AV_PIX_FMT_NONE {
            if *next == wanted.hardware {
                #[cfg(windows)]
                if wanted.bind_textures && *next == AV_PIX_FMT_D3D11
                    && let Err(reason) = bind_frames(context, *next) {
                        eprintln!("nightjar: the decoder's textures cannot be made readable ({reason}); its pictures are copied instead");
                    }
                // Linux and macOS (unix): configure Vulkan video frames context during get_format.
                #[cfg(unix)]
                if let Some(pictures) = wanted.vulkan
                    && let Err(reason) = crate::vulkan_video::frames_context(context, pictures)
                {
                    // The decoder then says it was refused, and the stream opens the next backend.
                    eprintln!("nightjar: Vulkan video cannot decode into the presenter's format: {reason}");
                    break;
                }
                return *next;
            }
            next = next.add(1);
        }
        if !wanted.required {
            next = formats;
            while *next != AV_PIX_FMT_NONE {
                let descriptor = av_pix_fmt_desc_get(*next);
                if !descriptor.is_null()
                    && (*descriptor).flags & u64::from(AV_PIX_FMT_FLAG_HWACCEL) == 0
                {
                    // Decoded in software, or (AV1, which has no software path in this decoder) not
                    // at all: never silently under the hardware decoder's name.
                    wanted.software.set(true);
                    return *next;
                }
                next = next.add(1);
            }
        }
        #[cfg(target_os = "linux")]
        if wanted.hardware == AV_PIX_FMT_DRM_PRIME {
            // The request decoder refused the bitstream. Let the pipeline replace it.
            wanted.software.set(true);
        }
        AV_PIX_FMT_NONE
    }
}

/// Makes the decoder's frames context with shader-readable textures, as Moonlight V+ PC does
/// (d3d11va.cpp, prepareDecoderContextInGetFormat), so `stream::direct` reads its slices in place.
/// On failure the context is left to FFmpeg's default.
#[cfg(windows)]
unsafe fn bind_frames(context: *mut AVCodecContext, format: AVPixelFormat) -> Result<(), String> {
    unsafe extern "C" {
        fn av_hwframe_ctx_init(reference: *mut AVBufferRef) -> c_int;
    }
    // SAFETY: caller guarantees `context` is an active FFmpeg codec context.
    unsafe {
        let context = &mut *context;
        av_buffer_unref(&mut context.hw_frames_ctx);
        let status = avcodec_get_hw_frames_parameters(context, context.hw_device_ctx, format, &mut context.hw_frames_ctx);
        if status < 0 {
            return Err(format!("frames parameters: {}", error(status)));
        }
        let frames = &mut *(*context.hw_frames_ctx).data.cast::<AVHWFramesContext>();
        let d3d = &mut *frames.hwctx.cast::<AVD3D11VAFramesContext>();
        d3d.BindFlags |= windows::Win32::Graphics::Direct3D11::D3D11_BIND_SHADER_RESOURCE.0 as u32;
        // ff_decode_get_hw_frames_ctx adds these 3 to the minimum FFmpeg asks for.
        if frames.initial_pool_size != 0 {
            frames.initial_pool_size += 3;
        }
        let status = av_hwframe_ctx_init(context.hw_frames_ctx);
        if status < 0 {
            av_buffer_unref(&mut context.hw_frames_ctx);
            return Err(format!("frames context: {}", error(status)));
        }
        Ok(())
    }
}

/// A software floor decoder standing in for the whole FFmpeg decoder (`VideoDecoder::sw`):
/// rav1d for the AV1 software rung, libde265 for the HEVC one, openh264 for the H.264 one,
/// behind the FFmpeg seam.
pub(super) enum SwDecoder {
    Av1(Box<SwAv1>),
    Hevc(Box<SwHevc>),
    H264(Box<SwH264>),
}

impl SwDecoder {
    pub(super) fn send(&mut self, data: &[u8], pts: i64, owner: Option<&FrameBytes>) -> i32 {
        match self {
            Self::Av1(sw) => sw.send(data, pts, owner),
            Self::Hevc(sw) => sw.send(data, pts),
            Self::H264(sw) => sw.send(data, pts),
        }
    }

    pub(super) fn receive(&mut self) -> Received {
        match self {
            Self::Av1(sw) => sw.receive(),
            Self::Hevc(sw) => sw.receive(),
            Self::H264(sw) => sw.receive(),
        }
    }

    pub(super) fn flush(&mut self) {
        match self {
            Self::Av1(sw) => sw.flush(),
            Self::Hevc(sw) => sw.flush(),
            Self::H264(sw) => sw.flush(),
        }
    }

    /// Marks the end of the input, so held pictures drain out of `receive`: libde265's
    /// end-of-stream flush. rav1d has no end-of-input marker (its held pictures already come out
    /// of `receive`'s drain) and openh264 holds no picture after a send, so both do nothing here.
    pub(super) fn finish(&mut self) {
        match self {
            Self::Av1(_) => {}
            Self::Hevc(sw) => sw.finish(),
            Self::H264(sw) => sw.finish(),
        }
    }
}

/// Whether this decoder takes an AV1 frame only as one `OBU_FRAME` (`av1_join`).
fn joins_frames(codec: Codec, hardware: Hardware) -> bool {
    #[cfg(target_vendor = "apple")]
    {
        codec == Codec::Av1 && hardware == Hardware::VideoToolbox
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (codec, hardware);
        false
    }
}

pub struct VideoDecoder {
    pub(super) context: *mut AVCodecContext,
    /// The codec `context` was opened for: kept to open a new context after a failure, on the
    /// same hardware device (`reopen`).
    found: *const AVCodec,
    /// The `AVCodecContext::extra_hw_frames` the decoder was opened with (`reopen`).
    extra_hw_frames: i32,
    pub(super) packet: *mut AVPacket,
    /// Packet buffers of `pool_size` bytes, reused frame to frame: a buffer allocated per frame
    /// costs page faults once frames are large (from about 1 MiB, high bitrates and key frames,
    /// Windows' heap maps a fresh block for each), measured at 0.14 ms per MiB on Windows 11.
    pub(super) pool: *mut AVBufferPool,
    pub(super) pool_size: usize,
    /// The bytes of the frame being sent (`lend`): a packet whose data lies in them goes to FFmpeg
    /// by reference instead of through a copy into `pool`.
    pub(super) lent: Option<FrameBytes>,
    /// Packets that went to FFmpeg by reference rather than copied, for the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) lent_packets: u64,
    pub(super) _format: Box<Format>,
    pub name: String,
    /// The backend this decoder opened with.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub hardware: Hardware,
    /// HEVC access units go to FFmpeg without the last shard's zero padding (`access_unit`).
    pub(super) trims_padding: bool,
    /// AV1 frames in two parts go to VideoToolbox joined (`av1_join`): what precedes the picture
    /// data of the frame being sent. `None` for every other decoder.
    pub(super) joined_head: Option<Vec<u8>>,
    /// VAAPI pictures go to the presenter as DMA-BUFs until the flag says the presenter cannot
    /// import them (`export_dmabuf`).
    // Linux and macOS (unix): DMA-BUF export opt-out flag.
    #[cfg(unix)]
    pub(super) dmabuf: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Whether VAAPI opened on the renderer's render node (`Pictures::vaapi_node`), or why not.
    // Linux and macOS (unix): tracks whether VAAPI opened on the renderer GPU.
    #[cfg(unix)]
    pub(super) vaapi_on_renderer: Result<(), String>,
    /// VAAPI pictures go to the GPU renderer mapped into Vulkan images (`map_to_vulkan`).
    // Linux and macOS (unix): VAAPI-to-Vulkan mapper state.
    #[cfg(unix)]
    pub(super) vulkan_map: Option<crate::vulkan_video::VaapiMap>,
    /// NVDEC pictures go to the GPU renderer copied by CUDA into Vulkan images (`map_to_vulkan`).
    // Linux and macOS (unix): CUDA-to-Vulkan mapper state.
    #[cfg(unix)]
    pub(super) cuda_map: Option<crate::vulkan_video::CudaMap>,
    /// Why NVDEC pictures go through memory to the GPU renderer after all (the CUDA copy could not
    /// be set up, or a copy failed), until the stream takes it for its toast (`take_cuda_fallback`).
    // Linux and macOS (unix): CUDA fallback diagnostic reason.
    #[cfg(unix)]
    pub(super) cuda_fallback: Option<String>,
    /// The empty frame of the last `receive` that brought no picture, for the next one: each
    /// decoded frame ends with such a call, so this saves an allocation per frame.
    pub(super) spare: Option<Frame>,
    /// The software floor standing in for the whole FFmpeg decoder, when FFmpeg could not
    /// open a software decoder at all (`open_for`): rav1d for AV1, libde265 for HEVC,
    /// openh264 for H.264.
    /// `send`/`receive` then go to it and `context` is never used. `None` for every FFmpeg
    /// decoder.
    pub(super) sw: Option<SwDecoder>,
    /// The empty frame structures the presenter gives back when it lets a picture go, for the
    /// decoder's next pictures: a stream allocates no frame per picture in steady state.
    pub(super) frames: std::sync::Arc<FramePool>,
    /// A hardware decoder made a picture that is not its hardware format: FFmpeg could not decode
    /// the stream with this backend after all and went to software. `told` once `renamed` has
    /// said so.
    pub(super) refused: bool,
    pub(super) told: bool,
    /// The V4L2 M2M decoder's device, once known (picture_wait.rs).
    pub(super) device: Option<i32>,
    /// Separate `D3D11_CREATE_DEVICE_VIDEO_SUPPORT` decode device bridged to SDL3's renderer via
    /// NT-handle shared textures and monitored `ID3D11Fence`s. None when decoding in software,
    /// running a probe-only device, or falling back to SDL3's shared renderer device.
    #[cfg(windows)]
    pub(super) d3d11_bridge: Option<std::sync::Arc<d3d11::DecodeBridge>>,
    /// Held D3D11 renderer/shared device when opened with `Hardware::D3d11`.
    #[cfg(windows)]
    pub(super) d3d11_device: Option<windows::Win32::Graphics::Direct3D11::ID3D11Device>,
    /// Latched D3D11 device-removal status after a send/receive/export failure.
    #[cfg(windows)]
    pub(super) d3d11_removed: D3d11Removal,
    /// A hardware decoder's time per picture in `send`, in FFmpeg's `receive` and in handing the
    /// picture on (DMA-BUF export, Vulkan map, copy to memory), summed up in the log when it
    /// closes after a stream's worth of pictures. Linux only.
    #[cfg(target_os = "linux")]
    pub(super) stages: Option<Box<Stages<4>>>,
}

/// The stages of `VideoDecoder::stages` (`sync` isolates synchronous `vaSyncSurface` GPU-decode wait
/// from DMA-BUF export/mapping in `hand-off`).
#[cfg(target_os = "linux")]
pub(super) const DECODE_STAGES: [&str; 4] = ["send", "receive", "sync", "hand-off"];

// An AVCodecContext moves between threads but is only accessed by its decoder thread.
unsafe impl Send for VideoDecoder {}

pub enum Received<F = Frame> {
    Frame(F),
    None,
    Error,
}

/// Whether a D3D11VA decode or bridge failure came from a lost/hung D3D11 device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum D3d11Removal {
    #[default]
    None,
    /// Only the dedicated D3D11VA decode device failed; the renderer device is still live.
    DecodeOnly,
    /// The renderer's D3D11 device (shared directly or paired with a bridge) was removed/reset.
    RendererLost,
}

/// The packet timebase a decoder is opened with (`pkt_timebase`, num and den): microseconds for
/// V4L2 M2M, whose buffers carry a pts as a timeval rescaled from `pkt_timebase` (else the
/// decoder's unset `time_base`, 0/1, which turns every pts into 0) to microseconds and back
/// (FFmpeg's v4l2_buffers.c). In microseconds both rescales are exact, so a picture keeps its
/// frame's number. The other decoders hand the pts through untouched.
pub fn packet_timebase(hardware: Hardware) -> Option<(i32, i32)> {
    (hardware == Hardware::V4l2m2m).then_some((1, 1_000_000))
}

/// The size a V4L2 M2M decoder is opened with (`Pictures::width`/`height`), when it is known.
/// FFmpeg copies it into its output and capture queues at open (`v4l2_m2m_dec.c`, the
/// `avctx->coded_width`/`coded_height` assignments), so the driver's first
/// `V4L2_EVENT_SOURCE_CHANGE` finds the size it already has and only starts decoding; without it,
/// the same event counts as a resolution change and FFmpeg reinitialises the capture buffers there
/// (Nightjar issue 77). Only V4L2 M2M: FFmpeg's other decoders take a preset size as a hint, and
/// their bitstreams set it anyway.
pub(super) fn v4l2_open_size(hardware: Hardware, pictures: Pictures) -> Option<(c_int, c_int)> {
    (hardware == Hardware::V4l2m2m && pictures.width > 0 && pictures.height > 0)
        .then_some((pictures.width as c_int, pictures.height as c_int))
}

/// Dimensions preserved across `VideoDecoder::reopen` for V4L2 M2M so `avcodec_open2` receives
/// the same preset size it opened with.
pub(super) fn reopen_size(
    hardware: Hardware,
    width: c_int,
    height: c_int,
    coded_width: c_int,
    coded_height: c_int,
) -> Option<(c_int, c_int, c_int, c_int)> {
    (hardware == Hardware::V4l2m2m && width > 0 && height > 0).then_some((
        width,
        height,
        if coded_width > 0 { coded_width } else { width },
        if coded_height > 0 { coded_height } else { height },
    ))
}

/// What FFmpeg's V4L2 M2M decoder makes of a packet's `pts` by the time it is a picture's, for a
/// decoder opened with `timebase` (`packet_timebase`; none leaves `time_base` at 0/1):
/// `v4l2_set_pts` rescales it to microseconds, `v4l2_get_pts` back (`av_rescale_q`, which
/// answers INT64_MIN for a zero denominator).
#[cfg(test)]
pub fn v4l2_pts_round_trip(pts: i64, timebase: Option<(i32, i32)>) -> i64 {
    let (num, den) = timebase.map_or((0, 1), |(num, den)| (i128::from(num), i128::from(den)));
    let rescale = |value: i128, from: (i128, i128), to: (i128, i128)| {
        let (b, c) = (from.0 * to.1, from.1 * to.0);
        if c == 0 { i64::MIN as i128 } else { (value * b + c / 2).div_euclid(c) }
    };
    let microseconds = rescale(i128::from(pts), (num, den), (1, 1_000_000));
    rescale(microseconds, (1, 1_000_000), (num, den)) as i64
}

/// `avcodec_send_packet` and `avcodec_receive_frame`'s AVERROR(EAGAIN): output must be read
/// before more input goes in, or no output is there yet.
// Unix (Linux and macOS): POSIX EAGAIN value from libc.
#[cfg(unix)]
pub const AGAIN: i32 = -libc::EAGAIN;
#[cfg(windows)]
pub const AGAIN: i32 = -11;

/// Why VA-API is left out while its driver's identity lookup is stalled.
#[cfg(target_os = "linux")]
const UNANSWERED: &str = "its driver has not answered yet";

/// Let FFmpeg select the device when this backend does not share one with the renderer.
fn open_default_device(context: &mut AVCodecContext, kind: AVHWDeviceType) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if kind == AV_HWDEVICE_TYPE_VAAPI && super::hardware::vaapi_unanswered(None) {
        return Err(UNANSWERED.into());
    }
    // FFmpeg owns the returned reference through the codec context.
    let status = unsafe {
        av_hwdevice_ctx_create(&mut context.hw_device_ctx, kind, ptr::null(), ptr::null_mut(), 0)
    };
    if status < 0 { Err(format!("no device: {}", error(status))) } else { Ok(()) }
}

#[cfg(target_os = "linux")]
pub(super) fn prime_candidate(codec: Codec, pictures: Pictures, hardware: Hardware, try_prime: bool) -> bool {
    try_prime && hardware == Hardware::V4l2m2m && codec == Codec::Hevc
        && !pictures.ten_bit && !pictures.chroma444 && !pictures.packed
}

impl VideoDecoder {
    /// Opens the first backend of `hardware.order()` that opens, logging each that does not
    /// (`failed`); the error names every one.
    pub fn open_first(
        codec: Codec,
        pictures: Pictures,
        hardware: Hardware,
        require_hardware: bool,
        failed: impl FnMut(Hardware, &str),
    ) -> Result<Self, String> {
        Self::open_any(codec, pictures, hardware.order(), require_hardware, failed)
    }

    /// `open_first` for the backends of `order`.
    pub fn open_any(
        codec: Codec,
        pictures: Pictures,
        order: Vec<Hardware>,
        require_hardware: bool,
        failed: impl FnMut(Hardware, &str),
    ) -> Result<Self, String> {
        Self::open_stream(codec, pictures, order, require_hardware, false, failed)
    }

    /// The stream and its decode probe can try Pi FFmpeg's request decoder at the
    /// V4L2 slot. A build or device without it keeps the normal M2M attempt in that slot.
    pub(crate) fn open_stream(
        codec: Codec,
        pictures: Pictures,
        order: Vec<Hardware>,
        require_hardware: bool,
        try_prime: bool,
        failed: impl FnMut(Hardware, &str),
    ) -> Result<Self, String> {
        #[cfg(not(target_os = "linux"))]
        let _ = try_prime;
        first_opened(order, |backend| {
            #[cfg(target_os = "linux")]
            if backend == Hardware::Vaapi && super::picture_check::left_out(codec, pictures) {
                return Err("it decoded the check into a wrong picture on this device".into());
            }
            #[cfg(target_os = "linux")]
            if prime_candidate(codec, pictures, backend, try_prime) {
                match Self::open_backend(codec, pictures, backend, 1, true, true) {
                    Ok(video) => return Ok(video),
                    Err(why) => eprintln!("nightjar: HEVC DRM PRIME unavailable ({why}), trying V4L2 M2M"),
                }
            }
            Self::open_for(codec, pictures, backend, 1, require_hardware)
        }, failed)
    }

    pub fn open(
        codec: Codec,
        hardware: Hardware,
        threads: i32,
        require_hardware: bool,
    ) -> Result<Self, String> {
        Self::open_for(codec, Pictures::default(), hardware, threads, require_hardware)
    }

    /// `open`, for a stream of `pictures` (which Vulkan video checks it decodes before opening).
    pub fn open_for(
        codec: Codec,
        pictures: Pictures,
        hardware: Hardware,
        threads: i32,
        require_hardware: bool,
    ) -> Result<Self, String> {
        Self::open_backend(codec, pictures, hardware, threads, require_hardware, false)
    }

    fn open_backend(
        codec: Codec,
        pictures: Pictures,
        hardware: Hardware,
        threads: i32,
        require_hardware: bool,
        prime: bool,
    ) -> Result<Self, String> {
        unsafe {
            let id = match codec {
                Codec::H264 => AV_CODEC_ID_H264,
                Codec::Hevc => AV_CODEC_ID_HEVC,
                Codec::Av1 => AV_CODEC_ID_AV1,
            };
            // Look up the patched format by name so stock FFmpeg headers work too.
            #[cfg(target_os = "linux")]
            if prime && crate::dmabuf::sand_format().is_none() {
                return Err("this FFmpeg lacks Raspberry Pi SAND support".into());
            }
            let mut found = if hardware == Hardware::V4l2m2m && !prime {
                // The V4L2 M2M decoders are decoders of their own, not hwaccels of FFmpeg's.
                let name = match codec {
                    Codec::H264 => c"h264_v4l2m2m",
                    Codec::Hevc => c"hevc_v4l2m2m",
                    Codec::Av1 => c"av1_v4l2m2m",
                };
                let found = avcodec_find_decoder_by_name(name.as_ptr());
                if found.is_null() {
                    return Err(format!("this FFmpeg has no {} decoder", name.to_string_lossy()));
                }
                found
            } else if codec == Codec::Av1 && hardware != Hardware::None {
                avcodec_find_decoder_by_name(c"av1".as_ptr())
            } else {
                ptr::null()
            };
            if found.is_null() {
                found = avcodec_find_decoder(id);
            }
            if found.is_null() {
                // The software rung (AV1, HEVC and H.264 floors) with no FFmpeg decoder at
                // all: the rav1d/libde265/openh264 floor opens instead, so the last resort
                // is the floor, not no decoder.
                if codec == Codec::Av1 && hardware == Hardware::None {
                    return Self::open_sw_av1(threads);
                }
                if codec == Codec::Hevc && hardware == Hardware::None {
                    return Self::open_sw_hevc(threads);
                }
                if codec == Codec::H264 && hardware == Hardware::None {
                    return Self::open_sw_h264(threads);
                }
                return Err("No decoder for this codec.".into());
            }
            let mut video = Self {
                context: avcodec_alloc_context3(found),
                found,
                extra_hw_frames: 0,
                packet: av_packet_alloc(),
                pool: ptr::null_mut(),
                pool_size: 0,
                lent: None,
                lent_packets: 0,
                _format: Box::new(Format {
                    hardware: AV_PIX_FMT_NONE,
                    required: require_hardware,
                    software: Default::default(),
                    #[cfg(windows)]
                    bind_textures: false,
                    // Linux and macOS (unix): Vulkan video format negotiation parameters.
                    #[cfg(unix)]
                    vulkan: matches!(hardware, Hardware::Vulkan(_)).then_some(pictures),
                }),
                name: CStr::from_ptr((*found).name).to_string_lossy().into_owned(),
                hardware,
                trims_padding: codec == Codec::Hevc,
                joined_head: joins_frames(codec, hardware).then(Vec::new),
                // Linux and macOS (unix): platform DMA-BUF / Vulkan / CUDA mapper state.
                #[cfg(unix)]
                dmabuf: None,
                // Linux and macOS (unix): renderer render-node VAAPI status.
                #[cfg(unix)]
                vaapi_on_renderer: Err("VAAPI was not asked to open on the renderer's GPU".into()),
                // Linux and macOS (unix): VAAPI-to-Vulkan mapper state.
                #[cfg(unix)]
                vulkan_map: None,
                // Linux and macOS (unix): CUDA-to-Vulkan mapper state.
                #[cfg(unix)]
                cuda_map: None,
                // Linux and macOS (unix): CUDA fallback reason.
                #[cfg(unix)]
                cuda_fallback: None,
                spare: None,
                sw: None,
                frames: std::sync::Arc::new(FramePool::new()),
                refused: false,
                device: None,
                told: false,
                #[cfg(windows)]
                d3d11_bridge: None,
                #[cfg(windows)]
                d3d11_device: None,
                #[cfg(windows)]
                d3d11_removed: D3d11Removal::None,
                #[cfg(target_os = "linux")]
                stages: (hardware != Hardware::None).then(|| Box::new(Stages::new(DECODE_STAGES))),
            };
            if video.context.is_null() || video.packet.is_null() {
                return Err("Could not allocate the video decoder.".into());
            }
            let context = &mut *video.context;
            context.opaque = (&mut *video._format as *mut Format).cast();
            let device_type = match hardware {
                Hardware::D3d11(_) => Some(AV_HWDEVICE_TYPE_D3D11VA),
                Hardware::Vaapi => Some(AV_HWDEVICE_TYPE_VAAPI),
                #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                Hardware::VideoToolbox => Some(AV_HWDEVICE_TYPE_VIDEOTOOLBOX),
                Hardware::Vulkan(_) => Some(AV_HWDEVICE_TYPE_VULKAN),
                Hardware::Cuda => Some(AV_HWDEVICE_TYPE_CUDA),
                Hardware::Auto(..) => return Err("the hardware order is not a backend of its own".into()),
                #[cfg(target_os = "linux")]
                Hardware::V4l2m2m if prime => Some(AV_HWDEVICE_TYPE_DRM),
                Hardware::None | Hardware::V4l2m2m => None,
            };
            if let Some(kind) = device_type {
                let mut index = 0;
                loop {
                    let config = avcodec_get_hw_config(found, index);
                    if config.is_null() {
                        if prime {
                            return Err("this FFmpeg lacks HEVC V4L2 request support through a DRM device".into());
                        }
                        return Err(format!("{} has no {} support in this FFmpeg", video.name, hardware.label()));
                    }
                    if (*config).device_type == kind
                        && (*config).methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0
                    {
                        video._format.hardware = (*config).pix_fmt;
                        break;
                    }
                    index += 1;
                }
                match hardware {
                    Hardware::D3d11(device) => {
                        #[cfg(windows)]
                        {
                            let (bridge, bind) = d3d11::open_device_context(context, kind, device, pictures)?;
                            video._format.bind_textures = bind;
                            video.d3d11_bridge = bridge;
                            video.d3d11_device = d3d11::clone_device_ref(device);
                        }
                        #[cfg(not(windows))]
                        {
                            let _ = device;
                            return Err("D3D11VA is only available on Windows.".into());
                        }
                    }
                    // Linux and macOS (unix): open VAAPI on the renderer's DRM render node when known.
                    #[cfg(unix)]
                    Hardware::Vaapi if pictures.vaapi_node.minor().is_some() => {
                        #[cfg(target_os = "linux")]
                        if super::hardware::vaapi_unanswered(pictures.vaapi_node.minor()) {
                            return Err(UNANSWERED.into());
                        }
                        let node = vaapi_node_path(pictures.vaapi_node.minor().unwrap_or_default());
                        let status = av_hwdevice_ctx_create(&mut context.hw_device_ctx, kind, node.as_ptr(), ptr::null_mut(), 0);
                        if status < 0 {
                            let why = format!("VAAPI does not open on {} ({})", node.to_string_lossy(), error(status));
                            let renderer = if matches!(pictures.vaapi_node, VaapiNode::Mapped(_)) { "GPU" } else { "OpenGL" };
                            eprintln!("nightjar: {why}; it opens on the default device, and its pictures may go through memory to the {renderer} renderer");
                            video.vaapi_on_renderer = Err(why);
                            open_default_device(context, kind)?;
                        } else {
                            video.vaapi_on_renderer = Ok(());
                        }
                    }
                    #[cfg(target_os = "linux")]
                    Hardware::V4l2m2m if prime => {
                        if video._format.hardware != AV_PIX_FMT_DRM_PRIME {
                            return Err("HEVC DRM device does not export PRIME frames".into());
                        }
                        open_default_device(context, kind)?;
                        video.name.push_str("_drm_prime");
                    }
                    Hardware::Vaapi | Hardware::Cuda => open_default_device(context, kind)?,
                    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                    Hardware::VideoToolbox => open_default_device(context, kind)?,
                    Hardware::Vulkan(gpu) => {
                        // Linux, macOS, and iOS (unix): share SDL's Vulkan GPU device with FFmpeg (stubbed outside Linux).
                        #[cfg(unix)]
                        {
                            context.hw_device_ctx = crate::vulkan_video::device_context(gpu.cast(), codec, pictures)?;
                        }
                        // Non-Unix platforms (Windows): Vulkan video decode is not used.
                        #[cfg(not(unix))]
                        {
                            let _ = (gpu, pictures);
                            return Err("Vulkan video decoding is only used on Linux.".into());
                        }
                    }
                    Hardware::None | Hardware::V4l2m2m | Hardware::Auto(..) => unreachable!(),
                }
                context.get_format = Some(select_format);
                #[cfg(windows)]
                let d3d11_bridge = video.d3d11_bridge.is_some();
                #[cfg(not(windows))]
                let d3d11_bridge = false;
                context.extra_hw_frames = decoder_extra_hw_frames(hardware, d3d11_bridge, pictures);
                video.extra_hw_frames = context.extra_hw_frames;
            }
            context.thread_count = if hardware == Hardware::None {
                threads
            } else {
                1
            };
            context.thread_type = FF_THREAD_SLICE as i32;
            if let Some((num, den)) = packet_timebase(hardware) {
                context.pkt_timebase = AVRational { num, den };
            }
            context.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            context.flags2 |= AV_CODEC_FLAG2_FAST as i32;
            let mut options = ptr::null_mut();
            if video.name == "libdav1d" {
                av_dict_set(&mut options, c"max_frame_delay".as_ptr(), c"1".as_ptr(), 0);
            }
            let v4l2_size = if prime { None } else { v4l2_open_size(hardware, pictures) };
            if let Some((width, height)) = v4l2_size {
                context.width = width;
                context.height = height;
                context.coded_width = width;
                context.coded_height = height;
            }
            #[cfg(target_os = "linux")]
            let devices = video.asynchronous().then(super::picture_wait::open_devices);
            let status = avcodec_open2(video.context, found, &mut options);
            av_dict_free(&mut options);
            #[cfg(target_os = "linux")]
            if status >= 0 && let Some(before) = devices {
                video.find_device(&before);
            }
            if status < 0 {
                // The software rung (AV1, HEVC and H.264 floors) FFmpeg cannot open its
                // decoder for: rav1d/libde265/openh264 decodes the stream instead, under its
                // own name. Hardware rungs keep the error, so the next backend is tried as
                // before.
                if codec == Codec::Av1 && hardware == Hardware::None {
                    let frames = video.frames.clone();
                    video.sw = SwAv1::with_pool(threads, frames)
                        .ok()
                        .map(|sw| SwDecoder::Av1(Box::new(sw)));
                    if video.sw.is_some() {
                        eprintln!(
                            "nightjar: FFmpeg cannot open an AV1 software decoder ({}); rav1d decodes this stream in software",
                            error(status)
                        );
                        video.name = "rav1d".into();
                        return Ok(video);
                    }
                }
                if codec == Codec::Hevc && hardware == Hardware::None {
                    let frames = video.frames.clone();
                    video.sw = SwHevc::with_pool(threads, frames)
                        .ok()
                        .map(|sw| SwDecoder::Hevc(Box::new(sw)));
                    if video.sw.is_some() {
                        eprintln!(
                            "nightjar: FFmpeg cannot open an HEVC software decoder ({}); libde265 decodes this stream in software",
                            error(status)
                        );
                        video.name = "libde265".into();
                        return Ok(video);
                    }
                }
                if codec == Codec::H264 && hardware == Hardware::None {
                    let frames = video.frames.clone();
                    video.sw = SwH264::with_pool(threads, frames)
                        .ok()
                        .map(|sw| SwDecoder::H264(Box::new(sw)));
                    if video.sw.is_some() {
                        eprintln!(
                            "nightjar: FFmpeg cannot open an H.264 software decoder ({}); openh264 decodes this stream in software",
                            error(status)
                        );
                        video.name = "openh264".into();
                        return Ok(video);
                    }
                }
                return Err(format!("Opening the decoder: {}", error(status)));
            }
            if let Some((width, height)) = v4l2_size {
                eprintln!("nightjar: V4L2 M2M {} opened for {width}x{height}", video.name);
            }
            video.name.push_str(match hardware {
                Hardware::D3d11(_) => "_d3d11va",
                Hardware::Vaapi => "_vaapi",
                #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                Hardware::VideoToolbox => "_videotoolbox",
                Hardware::Vulkan(_) => "_vulkan",
                Hardware::Cuda => "_nvdec",
                Hardware::None | Hardware::V4l2m2m | Hardware::Auto(..) => "",
            });
            Ok(video)
        }
    }

    /// The rav1d floor as a `VideoDecoder`, for the AV1 software rung when FFmpeg has no
    /// AV1 decoder at all: an unopened FFmpeg context (kept allocated so teardown is the
    /// usual one) whose `send`/`receive` go to rav1d, and whose every other answer the
    /// pipeline reads (`Hardware::None`, not pooled, not asynchronous) is the software
    /// decoder it is.
    fn open_sw_av1(threads: i32) -> Result<Self, String> {
        let frames = std::sync::Arc::new(FramePool::new());
        let sw = SwAv1::with_pool(threads, frames.clone())
            .map_err(|why| format!("FFmpeg has no AV1 software decoder, and rav1d cannot open either: {why}"))?;
        Self::finish_sw("rav1d", SwDecoder::Av1(Box::new(sw)), frames)
    }

    /// The libde265 floor as a `VideoDecoder`, for the HEVC software rung when FFmpeg has
    /// no HEVC decoder at all: `open_sw_av1`'s shape with the HEVC floor in it (an unopened
    /// FFmpeg context kept allocated so teardown is the usual one, `send`/`receive` going
    /// to libde265, which trims the shard padding itself in `SwHevc::send`).
    fn open_sw_hevc(threads: i32) -> Result<Self, String> {
        let frames = std::sync::Arc::new(FramePool::new());
        let sw = SwHevc::with_pool(threads, frames.clone()).map_err(|why| {
            format!("FFmpeg has no HEVC software decoder, and libde265 cannot open either: {why}")
        })?;
        Self::finish_sw("libde265", SwDecoder::Hevc(Box::new(sw)), frames)
    }

    /// The openh264 floor as a `VideoDecoder`, for the H.264 software rung when FFmpeg has
    /// no H.264 decoder at all: `open_sw_av1`'s shape with the H.264 floor in it (an unopened
    /// FFmpeg context kept allocated so teardown is the usual one, `send`/`receive` going
    /// to openh264, which copies its pictures into pooled frames inside its own `send`).
    fn open_sw_h264(threads: i32) -> Result<Self, String> {
        let frames = std::sync::Arc::new(FramePool::new());
        let sw = SwH264::with_pool(threads, frames.clone()).map_err(|why| {
            format!("FFmpeg has no H.264 software decoder, and openh264 cannot open either: {why}")
        })?;
        Self::finish_sw("openh264", SwDecoder::H264(Box::new(sw)), frames)
    }

    fn finish_sw(
        name: &str,
        sw: SwDecoder,
        frames: std::sync::Arc<FramePool>,
    ) -> Result<Self, String> {
        // SAFETY: Allocations FFmpeg owns from here on, as in `open_for`; a null codec context
        // is never opened or sent to (every entry point branches to `sw` first).
        let (mut context, mut packet) = unsafe { (avcodec_alloc_context3(ptr::null()), av_packet_alloc()) };
        if context.is_null() || packet.is_null() {
            // SAFETY: Free whichever partial allocation succeeded before returning the error.
            unsafe {
                if !context.is_null() {
                    avcodec_free_context(&mut context);
                }
                if !packet.is_null() {
                    av_packet_free(&mut packet);
                }
            }
            return Err("Could not allocate the video decoder.".into());
        }
        Ok(Self {
            context,
            found: ptr::null(),
            extra_hw_frames: 0,
            packet,
            pool: ptr::null_mut(),
            pool_size: 0,
            lent: None,
            lent_packets: 0,
            _format: Box::new(Format {
                hardware: AV_PIX_FMT_NONE,
                required: false,
                software: Default::default(),
                #[cfg(windows)]
                bind_textures: false,
                // Linux and macOS (unix): Vulkan video parameters exist only on unix targets.
                #[cfg(unix)]
                vulkan: None,
            }),
            name: name.into(),
            hardware: Hardware::None,
            trims_padding: false,
            joined_head: None,
            // Linux and macOS (unix): dmabuf frame state exists only on unix targets.
            #[cfg(unix)]
            dmabuf: None,
            // Linux and macOS (unix): VAAPI-on-renderer state exists only on unix targets.
            #[cfg(unix)]
            vaapi_on_renderer: Err("no FFmpeg decoder".into()),
            // Linux and macOS (unix): Vulkan map state exists only on unix targets.
            #[cfg(unix)]
            vulkan_map: None,
            // Linux and macOS (unix): CUDA map state exists only on unix targets.
            #[cfg(unix)]
            cuda_map: None,
            // Linux and macOS (unix): CUDA fallback state exists only on unix targets.
            #[cfg(unix)]
            cuda_fallback: None,
            spare: None,
            sw: Some(sw),
            frames,
            refused: false,
            device: None,
            told: false,
            #[cfg(windows)]
            d3d11_bridge: None,
            #[cfg(windows)]
            d3d11_device: None,
            #[cfg(windows)]
            d3d11_removed: D3d11Removal::None,
            #[cfg(target_os = "linux")]
            stages: None,
        })
    }

    /// The picture structures this decoder made, and the ones a picture gave back
    /// (`FramePool`): a stream that reuses them allocates only the first few.
    #[cfg(test)]
    pub fn frame_allocations(&self) -> (u64, u64) {
        self.frames.counts()
    }

    /// Drops FFmpeg's buffered packets and reference pictures (`avcodec_flush_buffers`) without
    /// clearing mid-stream renderer mappers or refusal flags: used after a decode failure
    /// (`DecodeStatus::NeedIdr`) on synchronous key-frame-recovery streams so stale DPB
    /// references do not linger until the next IDR.
    pub fn flush_buffers(&mut self) {
        if let Some(sw) = &mut self.sw {
            sw.flush();
            return;
        }
        // SAFETY: the context is allocated and opened, on its decoder thread.
        unsafe { avcodec_flush_buffers(self.context) };
    }

    /// Empties the decoder for a stream that starts over on it (a reconnect reusing it): no
    /// picture of the last stream can come out, and the maps to the renderer are made again for
    /// the stream's own (`pipeline::Decoder::install`).
    pub fn flush(&mut self) {
        if let Some(sw) = &mut self.sw {
            sw.flush();
        } else {
            // SAFETY: the context is allocated and opened; flushing it drops its queued packets and
            // reference pictures.
            unsafe { avcodec_flush_buffers(self.context) };
        }
        self.lent = None;
        self.spare = None;
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if self.sw.is_none() {
            // A late presenter may still map a picture of the previous stream.
            if std::sync::Arc::strong_count(&self.frames) == 1 {
                self.frames.finish_readbacks();
            } else {
                self.frames = std::sync::Arc::new(FramePool::new());
            }
        }
        self.refused = false;
        self.told = false;
        self._format.software.set(false);
        // Linux and macOS (unix): clear DMA-BUF, Vulkan, and CUDA mappers across stream restart.
        #[cfg(unix)]
        {
            self.dmabuf = None;
            self.vulkan_map = None;
            self.cuda_map = None;
            self.cuda_fallback = None;
        }
    }

    /// Opens the codec context again for the same stream parameters, on the same hardware device:
    /// after a decoder failed, a new context is what recovers, but a VA-API, Vulkan, D3D11VA or
    /// VideoToolbox device costs what the stream's start did to make. The pictures' pool and any
    /// frame in flight go with the old context.
    pub fn reopen(&mut self) -> Result<(), String> {
        // The rav1d floor has no context to reopen: flushing it is the fresh start.
        if let Some(sw) = &mut self.sw {
            sw.flush();
            return Ok(());
        }
        unsafe {
            let mut previous = self.context;
            let before = &mut *previous;
            let device = std::mem::replace(&mut before.hw_device_ctx, ptr::null_mut());
            let (threads, timebase) = (before.thread_count, before.pkt_timebase);
            let dimensions = reopen_size(self.hardware, before.width, before.height, before.coded_width, before.coded_height);
            let fresh = avcodec_alloc_context3(self.found);
            if fresh.is_null() {
                before.hw_device_ctx = device;
                return Err("Could not allocate the video decoder again.".into());
            }
            self.context = fresh;
            avcodec_free_context(&mut previous);
            self.lent = None;
            self.spare = None;
            self.refused = false;
            self.told = false;
            let context = &mut *fresh;
            context.opaque = (&mut *self._format as *mut Format).cast();
            context.hw_device_ctx = device;
            self._format.software.set(false);
            if self.extra_hw_frames != 0 {
                context.extra_hw_frames = self.extra_hw_frames;
                context.get_format = Some(select_format);
            }
            context.thread_count = threads;
            context.thread_type = FF_THREAD_SLICE as i32;
            context.pkt_timebase = timebase;
            context.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            context.flags2 |= AV_CODEC_FLAG2_FAST as i32;
            if let Some((width, height, coded_width, coded_height)) = dimensions {
                context.width = width;
                context.height = height;
                context.coded_width = coded_width;
                context.coded_height = coded_height;
            }
            let mut options = ptr::null_mut();
            if self.name == "libdav1d" {
                av_dict_set(&mut options, c"max_frame_delay".as_ptr(), c"1".as_ptr(), 0);
            }
            // The device closed with the last context.
            self.device = None;
            #[cfg(target_os = "linux")]
            let devices = self.asynchronous().then(super::picture_wait::open_devices);
            let status = avcodec_open2(self.context, self.found, &mut options);
            av_dict_free(&mut options);
            if status < 0 {
                return Err(format!("Opening the decoder again: {}", error(status)));
            }
            #[cfg(target_os = "linux")]
            if let Some(before) = devices {
                self.find_device(&before);
            }
            Ok(())
        }
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(summary) = self.stages.as_ref().and_then(|stages| stage_summary(stages)) {
            eprintln!("nightjar: {} decode stages {summary} (wall time; sync waits for GPU decode)", self.name);
        }
        #[cfg(target_os = "linux")]
        let log_vk_close = self.name.ends_with("_vulkan");
        #[cfg(target_os = "linux")]
        if log_vk_close {
            eprintln!("nightjar: closing {} decoder", self.name);
        }
        unsafe {
            avcodec_free_context(&mut self.context);
            av_packet_free(&mut self.packet);
            av_buffer_pool_uninit(&mut self.pool);
        }
        #[cfg(target_os = "linux")]
        if log_vk_close {
            eprintln!("nightjar: closed {} decoder", self.name);
        }
    }
}
