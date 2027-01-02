//! The parts the session drives on its own threads: the video decoder, the audio renderer
//! and the connection listener. They hand decoded pictures, notices and control events to
//! the UI thread through [`Shared`].

use std::collections::VecDeque;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
use std::ffi::OsStr;
use std::sync::Arc;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic generation bumped whenever a video decoder (or `DecodeBridge`) is rebuilt or
/// replaced so presentation passes (`Direct`, `PlanesPass`) drop stale COM texture caches at once.
static DECODER_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Current decoder rebuild generation.
pub fn decoder_generation() -> u64 {
    DECODER_GENERATION.load(Ordering::Acquire)
}

/// Advances [`decoder_generation`] after a decoder rebuild or backend replacement.
pub(crate) fn bump_decoder_generation() -> u64 {
    DECODER_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
}

mod audio;
mod audio_list;
mod chip_time;
#[cfg(windows)]
mod d3d12_direct;
mod ffmpeg;
#[cfg(all(test, any(windows, target_os = "linux")))]
mod loss_clips;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
mod macos_vt_direct;
#[cfg(any(target_os = "linux", all(windows, test)))]
mod native_check;
mod native_common;
#[cfg(target_os = "linux")]
mod native_report;
#[cfg(any(windows, test))]
mod preparation;
mod shared;
mod v4l2_direct;
#[cfg(target_os = "linux")]
mod vaapi_direct;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
mod vk_direct;

#[cfg(any(windows, target_vendor = "apple", test))]
pub(super) use audio::effective_stream_gain;
pub use audio::{
    Audio, audio_renderer, audio_renderer_with_hires, passthrough_codecs, playback_device_names,
    resolve_playback_device,
    sound_period_offered,
};
pub(super) use audio::{AudioDecoder, NO_OUTPUT};
pub use audio_list::{GuardedList, Lockable};
pub use chip_time::ChipTick;
pub use ffmpeg::MAC_CPU_INSTEAD;
pub(super) use ffmpeg::{Attempt, backends_after, map_to_vulkan};
#[cfg(target_os = "linux")]
pub use native_report::check_decoders;
pub(super) use shared::DecoderDescription;
pub use shared::{Counters, DecodeWindow, Decoded, Events, GpuDevice, Notice, Shared};
#[cfg(target_os = "linux")]
pub use vaapi_direct::check_native_ahead;
#[cfg(all(target_os = "linux", test))]
pub(super) use vk_direct::shared_device as vk_shared_device;

use super::pyrowave::Failure;
use crate::config::NativeDecoding;
use crate::media::{self, Hardware};
use crate::strings::trf;
use ffmpeg::{
    Escalation, Failing, InFlight, codec_of, gpu_pyrowave, log_unavailable, mac_cpu_instead,
    pool_waiting, recovers_with_rfi, stood_in_for_vaapi,
};
use nightjar_core::sdp::{
    VIDEO_FORMAT_MASK_10BIT, VIDEO_FORMAT_MASK_PYROWAVE, VIDEO_FORMAT_MASK_YUV444,
};
use nightjar_core::session::{self, DecodeStatus, VideoDecoder, VideoSetup};
use nightjar_core::video::Frame;

pub fn lock<L: Lockable>(mutex: &L) -> L::Guard<'_> {
    mutex.lock_inner()
}

/// A failure of PyroWave's GPU decoding, for the dialog that ends the stream: what happened in the
/// user's language, then the device's own words.
fn pyrowave_gpu_failed(error: &dyn std::fmt::Display) -> Notice {
    Notice::DecoderFailed(format!(
        "{}: {error}",
        crate::strings::tr("PyroWave GPU decoding unavailable")
    ))
}

/// The environment override for the native decoder rungs: exact values `"1"` and `"0"` only.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) const NATIVE_DECODER_ENVIRONMENT: &str = "NIGHTJAR_NATIVE_DECODER";

/// The environment's say on the native rungs, tri-state: `"1"` forces them on, `"0"` forces
/// them off, and anything else (unset, empty, or any other value) leaves the choice to the
/// `native_decoding` setting. Pure so the mapping tests on any host.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn native_env_override(value: Option<&OsStr>) -> Option<bool> {
    match value {
        Some(value) if value == OsStr::new("1") => Some(true),
        Some(value) if value == OsStr::new("0") => Some(false),
        _ => None,
    }
}

/// Runs `read` at most once across calls sharing `cell` and returns the cached value
/// thereafter: the pure core of the environment override's caching, testable with a counting
/// source. Only the environment part is cached; the setting resolves per stream.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
fn native_env_cached(
    cell: &OnceLock<Option<bool>>,
    read: impl FnOnce() -> Option<bool>,
) -> Option<bool> {
    *cell.get_or_init(read)
}

/// The process's cached environment override for the native rungs (read once, like the old
/// env-only switch): `Some(true)`/`Some(false)` force the rungs on/off, `None` defers to
/// the setting.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
fn native_env_override_cached() -> Option<bool> {
    static OVERRIDE: OnceLock<Option<bool>> = OnceLock::new();
    native_env_cached(&OVERRIDE, || {
        native_env_override(std::env::var_os(NATIVE_DECODER_ENVIRONMENT).as_deref())
    })
}

/// One stream's native-decoder verdict: the environment override when it speaks, else the
/// `native_decoding` setting the decoder was built with.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn resolve_native_decoding(
    env_override: Option<bool>,
    setting: NativeDecoding,
) -> NativeDecoding {
    match env_override {
        Some(true) => NativeDecoding::On,
        Some(false) => NativeDecoding::Off,
        None => setting,
    }
}

/// What the native rungs may take of a stream built with `setting` (`Decoder::native_decoding`).
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn native_decoding_for(setting: NativeDecoding) -> NativeDecoding {
    resolve_native_decoding(native_env_override_cached(), setting)
}

/// The check clips cover only unpacked 8-bit 4:2:0. Explicit On retains each
/// backend's full format support.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
fn native_for_format(mode: NativeDecoding, format: u32, packed: bool) -> NativeDecoding {
    if mode == NativeDecoding::Automatic
        && (!cfg!(target_os = "linux")
            || packed
            || format & (VIDEO_FORMAT_MASK_10BIT | VIDEO_FORMAT_MASK_YUV444) != 0)
    {
        NativeDecoding::Off
    } else {
        mode
    }
}

/// How a native rung's decode failure relates to the stream's parameter identity,
/// classified by the driver that owns the session (each session only exposes
/// `BadParams(&'static str)` for these refusals, so the mapping is per codec in
/// the drivers and pinned by their tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RebuildKind {
    /// The session refused because the parameter identity changed under it: an
    /// SPS/PPS/VPS fingerprint or sizing mismatch, an AV1 sequence change, or
    /// (V4L2) the capture format moved (`SourceChanged`, detected by the driver
    /// re-reading `VIDIOC_G_FMT`). Only these may rebuild in-rung.
    ParameterChange,
    /// Anything else: a generic `BadParams` (a derivation the session refuses on
    /// this picture's own contents, e.g. a malformed slice header), device/DPB/
    /// timeout failures. Never rebuilds: a fresh session would refuse the same
    /// picture the same way, and today's sticky fallback stands.
    Other,
}

/// Whether a failed access unit may be retried once on a freshly rebuilt
/// session and parser: only a parameter-identity change on a keyframe. A
/// non-keyframe cannot be retried on a new session (it references pictures
/// decoded under the old parameters, and usually does not even carry the new
/// parameter sets), so it keeps the sticky FFmpeg fallback. The drivers add
/// the once-per-AU guard themselves (`already_rebuilt`); there is deliberately
/// no per-stream rebuild cap: the guard bounds the work per access unit, a
/// retry that fails still falls back stickily, and a stream that legitimately
/// reconfigures at every IDR (resolution/format switching at each keyframe)
/// is served by rebuilds that succeed — capping successes would re-break
/// exactly that stream. The rebuild count is kept for the log line instead.
#[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
pub(super) fn rebuild_decision(kind: RebuildKind, is_keyframe: bool) -> bool {
    kind == RebuildKind::ParameterChange && is_keyframe
}

/// Decodes with FFmpeg on the session's decoder thread.
pub struct Decoder {
    pub shared: Arc<Shared>,
    pub hardware: Hardware,
    pub decoder: Option<media::VideoDecoder>,
    pub software_threads: i32,
    setup: Option<VideoSetup>,
    pyrowave: Option<super::pyrowave::Pyrowave>,
    early: bool,
    /// The `native_decoding` setting: which streams Nightjar's own hardware decoders may take
    /// from FFmpeg where a rung can run (still subject to the `NIGHTJAR_NATIVE_DECODER` override).
    native_decoding: NativeDecoding,
    /// The renderer's GPU device when PyroWave is to be decoded on the GPU (`pyrowave_decoder = gpu`).
    gpu: Option<GpuDevice>,
    /// The presenter imports VAAPI pictures as DMA-BUFs (`crate::dmabuf`).
    dmabuf: bool,
    /// The pictures go straight onto a display plane (`kms_scanout`), which takes 10-bit too.
    kms_planes: bool,
    /// Only HEVC Main can try PRIME. Its refusal leaves ordinary V4L2 M2M available.
    prime_refused: bool,
    /// Whether SDL's active renderer is `"metal"` (required for Apple direct VideoToolbox).
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
        allow(dead_code)
    )]
    metal_renderer: bool,
    /// Whether SDL's active renderer is `"gpu"` (Apple direct VideoToolbox 4:4:4's
    /// plane-shader presenter runs there; 4:2:0 still needs `"metal"`).
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
        allow(dead_code)
    )]
    gpu_renderer: bool,
    /// Keeps `hardware`'s device alive while this decoder may open on it.
    _device: media::DeviceRef,
    /// Measurement: where the first `PYROWAVE_DUMP_FRAMES` envelopes go (`NIGHTJAR_PYROWAVE_DUMP`),
    /// and how many were written.
    dump: Option<(std::path::PathBuf, u32)>,
    /// Frames that failed since the last picture.
    failing: Failing,
    /// Last `shared.counters.decoded` value observed by `submit`, so asynchronous decoder
    /// callbacks (direct VideoToolbox) completing between submits reset `self.failing`.
    last_seen_decoded: u64,
    /// The frame being submitted failed for data lost on the way (`Failure::Loss`).
    lost: bool,
    /// A PyroWave GPU decode failed on its device since the decoder was installed: the stream
    /// that follows opens its own instead of starting on one that failed.
    pyrowave_failed: bool,
    /// Pictures from a hardware pool that may wait for the presenter ([`pool_waiting`]).
    pool_waiting: usize,
    /// The times of the frames sent to the FFmpeg decoder whose pictures have not come out, in
    /// order: an asynchronous decoder's picture belongs to an earlier frame than the one sent.
    in_flight: VecDeque<InFlight>,
    /// The FFmpeg decoder made a picture since it was opened: from then on a frame without one
    /// is a decode failure (synchronous decoders).
    pictured: bool,
    /// The decoder was taken from the stream before (`decoder_cache`): its frames pool may not
    /// fit this stream even when the announced parameters match (a coded size or profile the key
    /// cannot see), so the first failed frame opens the context again at once.
    reused: bool,
    /// The renderer generation this session's decoder was made under (`decoder_cache::generation`).
    generation: u64,
    /// A packed full chroma stream's VAAPI pictures are mapped into Vulkan: a failed import in
    /// `receive` drops the map, and the doctor learns the pictures go through memory from then.
    packed_mapped: bool,
    /// The stream's VAAPI pictures are mapped into the GPU renderer's Vulkan images: a failed
    /// import in `receive` drops the map, and Vulkan video takes the stream over where it can
    /// (`vulkan_for_unmapped`).
    vaapi_mapped: bool,
    #[cfg(target_os = "linux")]
    clock_hold: Option<std::fs::File>,
    /// "AMD stable clocks" in the settings (`gpu_clocks::hold`).
    #[cfg(target_os = "linux")]
    stable_clocks: bool,
    /// The stream format Vulkan video decodes in place of a VAAPI decoder whose pictures could
    /// not be mapped: should FFmpeg take it to software, VAAPI through memory is next, not software.
    stands_in: Option<u32>,
    /// The backends FFmpeg took to software for a stream format (`VideoSetup::format`), left
    /// out when the decoder is opened again for it.
    refused: Vec<(Hardware, u32)>,
    /// Waits for the chip to end FFmpeg's and PyroWave's pictures; the built-in decoders have
    /// their own.
    chip: chip_time::ChipClock,
    /// Finds the end of `decoder`'s pictures.
    ends: media::FrameEnds,
    /// When the FFmpeg decoder was installed (session clock, us): pictures ready before that are
    /// another decoder's.
    installed_us: u64,
    /// D3D11VA decode device already rebuilt once after device removal since the last picture.
    d3d11_rebuilt: bool,
    /// D3D11 removal observed during `decode_frame`, consumed by `submit`.
    pub(super) last_d3d11_removal: media::D3d11Removal,
    /// Set when `decode_frame` just switched to FFmpeg via `fallback_from_vt_direct`, so
    /// `VideoDecoder::submit` does not evaluate `after_frame_checked` against the brand-new
    /// decoder before it has received frame 1.
    skip_after_frame: bool,
    /// Direct Apple `VTDecompressionSession` decoder (bypasses FFmpeg's synchronous wrapper).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    vt_direct: Option<macos_vt_direct::VtDirect>,
    /// Direct VideoToolbox failed or was refused by the presenter for this stream: fall back to
    /// FFmpeg for the remainder of the stream.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    vt_direct_refused: bool,
    /// Said once per stream: the packed-444 direct-VideoToolbox refusal below (the
    /// note is re-entered on fallback setups, so it must not repeat).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    vt_packed444_noted: bool,
    /// Native Vulkan Video H.264 decoder (bypasses FFmpeg; only when native decoders are enabled).
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    vk_direct: Option<vk_direct::VkDirect>,
    /// Native Vulkan video failed or was refused for this stream: fall back to FFmpeg for the
    /// remainder of the stream (sticky, like `vt_direct_refused`).
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    vk_refused: bool,
    /// Native D3D12VA H.264 decoder (bypasses FFmpeg; only when native decoders are enabled, Windows).
    #[cfg(windows)]
    d3d12_direct: Option<d3d12_direct::D3d12Direct>,
    /// Native D3D12VA failed or was refused for this stream: fall back to FFmpeg for the
    /// remainder of the stream (sticky, like `vk_refused`).
    #[cfg(windows)]
    d3d12_refused: bool,
    /// Native V4L2 M2M H.264/HEVC decoder (bypasses FFmpeg; only when native decoders are enabled, Linux).
    #[cfg(target_os = "linux")]
    v4l2_direct: Option<v4l2_direct::V4l2Direct>,
    /// Native V4L2 failed or was refused for this stream: fall back to FFmpeg for the
    /// remainder of the stream (sticky, like `vk_refused`).
    #[cfg(target_os = "linux")]
    v4l2_refused: bool,
    /// Native VA-API decoder (bypasses FFmpeg; only when native decoders are enabled, Linux).
    #[cfg(target_os = "linux")]
    vaapi_direct: Option<vaapi_direct::VaapiDirect>,
    /// Native VA-API failed or was refused for this stream: fall back to FFmpeg for the
    /// remainder of the stream (sticky, like `vk_refused`).
    #[cfg(target_os = "linux")]
    vaapi_refused: bool,
    /// Test-only hook to trigger `fallback_from_vt_direct` inside `VideoDecoder::submit` on any OS.
    #[cfg(test)]
    vt_direct_test_fallback: Option<&'static str>,
    /// Test-only V4L2 node, standing in for a real device in setup tests.
    #[cfg(all(test, target_os = "linux"))]
    v4l2_test_node: Option<String>,
}

impl Decoder {
    pub fn new(shared: Arc<Shared>, hardware: Hardware) -> Self {
        // Slice threads only (`thread_type`): a 4K host stream carries four slices (the host's
        // automatic slice delivery), and a timed 4K software decode gained nothing beyond four
        // threads, so the cap is the stream's slice count, not this machine's cores. More threads
        // also cannot help a one-slice 1080p stream, and frame threading would add frames of latency.
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4)) as i32;
        let last_seen_decoded = shared.counters.decoded.load(Ordering::Relaxed);
        Self {
            shared,
            hardware,
            decoder: None,
            software_threads: threads,
            setup: None,
            pyrowave: None,
            early: false,
            native_decoding: NativeDecoding::Off,
            gpu: None,
            dmabuf: false,
            kms_planes: false,
            prime_refused: false,
            metal_renderer: false,
            gpu_renderer: false,
            _device: media::DeviceRef::default(),
            dump: std::env::var_os("NIGHTJAR_PYROWAVE_DUMP")
                .filter(|dir| !dir.is_empty())
                .map(|dir| (dir.into(), 0)),
            failing: Failing::default(),
            last_seen_decoded,
            lost: false,
            pyrowave_failed: false,
            pool_waiting: media::EXTRA_HW_FRAMES as usize - media::HELD_BEYOND_WAITING,
            in_flight: VecDeque::new(),
            pictured: false,
            reused: false,
            generation: 0,
            packed_mapped: false,
            vaapi_mapped: false,
            #[cfg(target_os = "linux")]
            clock_hold: None,
            #[cfg(target_os = "linux")]
            stable_clocks: false,
            stands_in: None,
            refused: Vec::new(),
            chip: Default::default(),
            ends: Default::default(),
            installed_us: 0,
            d3d11_rebuilt: false,
            last_d3d11_removal: media::D3d11Removal::None,
            skip_after_frame: false,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            vt_direct: None,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            vt_direct_refused: false,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            vt_packed444_noted: false,
            #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
            vk_direct: None,
            #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
            vk_refused: false,
            #[cfg(windows)]
            d3d12_direct: None,
            #[cfg(windows)]
            d3d12_refused: false,
            #[cfg(target_os = "linux")]
            v4l2_direct: None,
            #[cfg(target_os = "linux")]
            v4l2_refused: false,
            #[cfg(target_os = "linux")]
            vaapi_direct: None,
            #[cfg(target_os = "linux")]
            vaapi_refused: false,
            #[cfg(test)]
            vt_direct_test_fallback: None,
            #[cfg(all(test, target_os = "linux"))]
            v4l2_test_node: None,
        }
    }

    /// A frame failed with no picture since the last one: after [`FAILING_FOR_US`] of that the
    /// FFmpeg decoder is opened again once on its device, and when that gives no picture either,
    /// made anew with a new hardware device of its own once (not on the renderer's device, which
    /// a rebuild would not change). When it still fails, a hardware decoder that made no
    /// picture since gives way to the next decoder; otherwise, or when PyroWave fails, the stream
    /// ends saying why instead of freezing.
    fn frame_failed(&mut self, now_us: u64) {
        let frames = self.failing.frames + 1;
        let for_ms = self
            .failing
            .since_us
            .map_or(0, |since| now_us.saturating_sub(since) / 1000);
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.vt_direct.is_some() {
            match self.failing.failed(now_us, true, true) {
                Escalation::Wait => {}
                Escalation::Reopen | Escalation::Rebuild => {
                    eprintln!(
                        "nightjar: direct VideoToolbox failed {frames} frames in a row over {for_ms} ms; resetting session"
                    );
                    if let Some(vt) = self.vt_direct.as_mut() {
                        vt.reset_session();
                    }
                }
                Escalation::GiveUp => {
                    self.fallback_from_vt_direct("it kept failing frames");
                }
            }
            return;
        }
        // The native rungs have no FFmpeg decoder installed while they are active, so the
        // generic ladder below would reach GiveUp at its first threshold (~3 frames over
        // 1 s) and end the stream. Mirroring the VideoToolbox branch above: the
        // Reopen/Rebuild stages only log here, because a rung waits for the key frame it asked
        // for by itself, and GiveUp falls back to FFmpeg stickily instead of ending the stream.
        // While the receiver holds everything back until that key frame, nothing counts here.
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        if self.vk_direct.is_some() {
            match self.failing.failed(now_us, true, true) {
                Escalation::Wait => {}
                Escalation::Reopen | Escalation::Rebuild => {
                    eprintln!(
                        "nightjar: native Vulkan video failed {frames} frames in a row over {for_ms} ms; waiting for a key frame"
                    );
                }
                Escalation::GiveUp => {
                    self.fallback_from_vk_direct("it kept failing frames");
                }
            }
            return;
        }
        #[cfg(windows)]
        if self.d3d12_direct.is_some() {
            match self.failing.failed(now_us, true, true) {
                Escalation::Wait => {}
                Escalation::Reopen | Escalation::Rebuild => {
                    eprintln!(
                        "nightjar: native D3D12VA failed {frames} frames in a row over {for_ms} ms; waiting for a key frame"
                    );
                }
                Escalation::GiveUp => {
                    self.fallback_from_d3d12_direct("it kept failing frames");
                }
            }
            return;
        }
        #[cfg(target_os = "linux")]
        if self.v4l2_direct.is_some() {
            match self.failing.failed(now_us, true, true) {
                Escalation::Wait => {}
                Escalation::Reopen | Escalation::Rebuild => {
                    eprintln!(
                        "nightjar: native V4L2 failed {frames} frames in a row over {for_ms} ms; waiting for a key frame"
                    );
                }
                Escalation::GiveUp => {
                    self.fallback_from_v4l2_direct("it kept failing frames");
                }
            }
            return;
        }
        #[cfg(target_os = "linux")]
        if self.vaapi_direct.is_some() {
            match self.failing.failed(now_us, true, true) {
                Escalation::Wait => {}
                Escalation::Reopen | Escalation::Rebuild => {
                    eprintln!(
                        "nightjar: native VA-API failed {frames} frames in a row over {for_ms} ms; waiting for a key frame"
                    );
                }
                Escalation::GiveUp => {
                    self.fallback_from_vaapi_direct("it kept failing frames");
                }
            }
            return;
        }
        let rebuildable = self
            .decoder
            .as_ref()
            .is_some_and(|decoder| match decoder.hardware {
                Hardware::Vaapi | Hardware::Cuda | Hardware::V4l2m2m => true,
                #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                Hardware::VideoToolbox => true,
                Hardware::D3d11(_) if decoder.owns_d3d11_device() => true,
                _ => false,
            });
        match self
            .failing
            .failed(now_us, self.decoder.is_some(), rebuildable)
        {
            Escalation::Wait => {}
            Escalation::Reopen => {
                eprintln!(
                    "nightjar: the video decoder failed {frames} frames in a row over {for_ms} ms with no picture; opening it again on its device"
                );
                self.log_decoder_failure();
                let setup = self.setup.expect("decoder setup precedes frames");
                // The codec context is what a failed decoder needs anew; its hardware device (a
                // VA-API, Vulkan, D3D11VA or VideoToolbox device costs what the start did) is kept.
                if !self.reopen_on_device(now_us) {
                    eprintln!("nightjar: opening it anew");
                    self.rebuild(&setup);
                }
            }
            Escalation::Rebuild => {
                // The reopened context made no picture: the decoder's own hardware device (VA-API,
                // VideoToolbox, V4L2) may be wedged (`avcodec_open2` does not touch it, FFmpeg sets
                // it up at the first frame), and a decoder with a new one is the last try before
                // the stream ends.
                eprintln!(
                    "nightjar: the video decoder failed {frames} frames in a row over {for_ms} ms after it was opened again; making it anew with a new hardware device"
                );
                let setup = self.setup.expect("decoder setup precedes frames");
                self.rebuild(&setup);
            }
            Escalation::GiveUp if self.never_pictured_hardware().is_some() => {
                // A hardware decoder that made no picture since it was opened again (V4L2 M2M on
                // an Odin 2 Portal that cannot set up its capture buffers, issue 77): the next
                // decoder, software after the last, takes over instead of the stream ending.
                let backend = self.never_pictured_hardware().expect("checked above");
                eprintln!(
                    "nightjar: {} failed {frames} frames in a row over {for_ms} ms after it was opened again, without a picture; trying the next decoder",
                    backend.label()
                );
                self.log_decoder_failure();
                self.replace_refused(backend);
                // The next decoder gets its own second and its own reopen.
                self.failing = Failing::default();
            }
            Escalation::GiveUp => {
                eprintln!(
                    "nightjar: the video decoder failed {frames} frames in a row over {for_ms} ms with no picture; ending the stream"
                );
                self.shared.notify(Notice::DecoderFailed(trf(
                    "The video decoder stopped working: no picture for {} s.",
                    &[&for_ms.div_ceil(1000)],
                )));
            }
        }
    }

    /// Drops the direct VideoToolbox decoder for this stream and falls back to FFmpeg's decoder
    /// chain (FFmpeg VideoToolbox or software).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
    pub(super) fn fallback_from_vt_direct(&mut self, reason: &str) {
        self.shared.clear_vt_decoder();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            self.vt_direct = None;
            self.vt_direct_refused = true;
        }
        self.leave_native("direct VideoToolbox", reason);
    }

    /// FFmpeg takes the stream over from the native decoder `label`, which the caller has
    /// dropped and refused for the rest of the stream.
    fn leave_native(&mut self, label: &str, reason: &str) {
        eprintln!("nightjar: {label} unavailable ({reason}); falling back to FFmpeg");
        self.failing = Failing::default();
        self.skip_after_frame = true;
        bump_decoder_generation();
        let Some(setup) = self.setup else { return };
        let opened = self.setup_with_notice(&setup, true);
        let Some(decoder) = self.decoder.as_ref().filter(|_| opened.is_ok()) else {
            self.failing.given_up = true;
            return;
        };
        #[cfg(any(target_os = "linux", windows))]
        if self.vk_refused || self.native_refused_here() {
            announce_native_fallback(&self.shared);
            return;
        }
        let notice = crate::strings::tr(NATIVE_FALLBACK);
        let shown = self.shared.counters.decoded.load(Ordering::Relaxed) > 0;
        if shown && decoder.hardware != Hardware::None {
            self.shared
                .notify(taken_over(decoder.hardware, notice.to_owned()));
        }
    }

    #[cfg(target_os = "linux")]
    fn native_refused_here(&self) -> bool {
        self.vaapi_refused || self.v4l2_refused
    }

    #[cfg(windows)]
    fn native_refused_here(&self) -> bool {
        self.d3d12_refused
    }

    /// Makes a native decoder, which the caller puts in place, the one of this stream. Its
    /// session opens on the first access unit.
    fn install_native(
        &mut self,
        name: &str,
        vt_acceleration: Option<super::macos_vt::VtAcceleration>,
    ) {
        self.shared.native_fallback.store(false, Ordering::Relaxed);
        eprintln!("nightjar: video decoder {name}");
        self.shared.set_decoder(name.to_owned(), vt_acceleration);
        *lock(&self.shared.packed_from_memory) = None;
        self.decoder = None;
        self.in_flight.clear();
        self.pictured = false;
        self.installed_us = session::now_us();
    }

    /// Drops the native Vulkan video decoder for this stream.
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    pub(super) fn fallback_from_vk_direct(&mut self, reason: &str) {
        self.vk_direct = None;
        self.vk_refused = true;
        self.leave_native("native Vulkan video", reason);
    }

    /// Drops the native V4L2 decoder for this stream.
    #[cfg(target_os = "linux")]
    pub(super) fn fallback_from_v4l2_direct(&mut self, reason: &str) {
        self.v4l2_direct = None;
        self.v4l2_refused = true;
        self.leave_native("native V4L2", reason);
    }

    /// Drops the native VA-API decoder for this stream.
    #[cfg(target_os = "linux")]
    pub(super) fn fallback_from_vaapi_direct(&mut self, reason: &str) {
        if let Some(driver) = self.vaapi_direct.take()
            && native_decoding_for(self.native_decoding) == NativeDecoding::Automatic
        {
            native_check::first_told(&driver.leave_out(reason));
        }
        self.vaapi_refused = true;
        self.leave_native("native VA-API", reason);
    }

    /// Drops the native D3D12VA decoder for this stream.
    #[cfg(windows)]
    pub(super) fn fallback_from_d3d12_direct(&mut self, reason: &str) {
        self.d3d12_direct = None;
        self.d3d12_refused = true;
        self.leave_native("native D3D12VA", reason);
    }

    #[cfg(test)]
    fn submit_decode_step(&mut self, frame: &Frame) -> DecodeStatus {
        if let Some(reason) = self.vt_direct_test_fallback.take() {
            self.fallback_from_vt_direct(reason);
            return DecodeStatus::NeedIdr;
        }
        self.decode_frame(frame)
    }

    #[cfg(not(test))]
    fn submit_decode_step(&mut self, frame: &Frame) -> DecodeStatus {
        self.decode_frame(frame)
    }

    /// Logs what stopped the stream's decoder while it is still there to ask (`log_why`).
    fn log_decoder_failure(&self) {
        if let Some(decoder) = &self.decoder {
            decoder.log_why();
        }
    }

    /// Drops the decoder, its device with it, and makes it anew; the stream ends saying why when
    /// that fails.
    fn rebuild(&mut self, setup: &VideoSetup) {
        self.decoder = None;
        bump_decoder_generation();
        if self.setup_with_notice(setup, false).is_err() || self.decoder.is_none() {
            self.failing.given_up = true;
            self.shared.notify(Notice::DecoderFailed(
                crate::strings::tr(
                    "The video decoder stopped working and could not be opened again.",
                )
                .to_owned(),
            ));
        }
    }

    /// Opens the stream's decoder context again on the device it has; false when it cannot (the
    /// caller then tries a new decoder or lets the stream end). Drops any half-open context on Err.
    fn reopen_on_device(&mut self, now_us: u64) -> bool {
        let reopened = self.decoder.as_mut().map_or_else(
            || Err("no decoder to open again".to_owned()),
            media::VideoDecoder::reopen,
        );
        match reopened {
            Ok(()) => {
                self.in_flight.clear();
                self.pictured = false;
                self.installed_us = now_us;
                true
            }
            Err(error) => {
                eprintln!(
                    "nightjar: the decoder could not be opened again on its device ({error})"
                );
                self.shared.clear_vt_decoder();
                self.decoder = None;
                false
            }
        }
    }

    /// The stream's hardware decoder when it has made no picture since it was opened.
    fn never_pictured_hardware(&self) -> Option<Hardware> {
        self.decoder
            .as_ref()
            .map(|decoder| decoder.hardware)
            .filter(|&backend| backend != Hardware::None && !self.pictured)
    }

    /// Responds immediately when D3D11 device removal/hang/reset breaks decoding instead of
    /// waiting through a 1-second retry storm and a futile same-device `reopen`.
    fn d3d11_device_failed(&mut self, removed: media::D3d11Removal) {
        self.log_decoder_failure();
        if removed == media::D3d11Removal::RendererLost || self._device.is_removed() {
            eprintln!("nightjar: D3D11 device was lost; stopping decoder for renderer recovery");
            self.decoder = None;
            bump_decoder_generation();
            self.in_flight.clear();
            self.failing.given_up = true;
            self.shared.notify(Notice::RenderDeviceLost(
                crate::strings::tr(crate::render_device::lost_reason()).to_owned(),
            ));
            return;
        }
        let Some(setup) = self.setup else { return };
        self.in_flight.clear();
        self.reused = false;
        if !self.d3d11_rebuilt {
            self.d3d11_rebuilt = true;
            eprintln!(
                "nightjar: D3D11VA decode device was removed; rebuilding on a fresh video device"
            );
            self.failing = Failing {
                reopened: true,
                rebuilt: true,
                ..Failing::default()
            };
            self.rebuild(&setup);
            return;
        }
        let backend = self.decoder.as_ref().map_or(self.hardware, |d| d.hardware);
        eprintln!(
            "nightjar: rebuilt D3D11VA decode device failed again; falling back to the next decoder"
        );
        self.replace_refused(backend);
        self.failing = Failing::default();
    }

    pub(super) fn after_frame_checked(
        &mut self,
        decoded: bool,
        need_idr: bool,
        removed: media::D3d11Removal,
        now_us: u64,
    ) {
        if removed != media::D3d11Removal::None {
            self.d3d11_device_failed(removed);
            return;
        }
        if decoded {
            self.d3d11_rebuilt = false;
        }
        self.after_frame(decoded, need_idr, now_us);
    }

    /// Counts a submitted frame towards [`Failing`]: a picture starts over, and a frame that failed
    /// in the decoder counts. One that only lost too much of its data on the way does not.
    fn after_frame(&mut self, decoded: bool, need_idr: bool, now_us: u64) {
        if decoded {
            self.failing.decoded();
            self.reused = false;
        } else if need_idr && !self.lost {
            if self.reused {
                // The frames pool of the last stream may not fit this one even though its
                // announced parameters matched (a coded size or profile the key cannot see):
                // one frame is too much to wait, so the context is opened again at once.
                self.reused = false;
                eprintln!(
                    "nightjar: the first picture on the decoder of the last stream failed; opening its context again on the same device"
                );
                if !self.reopen_on_device(now_us) {
                    let setup = self.setup.expect("decoder setup precedes frames");
                    self.rebuild(&setup);
                }
                return;
            }
            self.frame_failed(now_us);
        }
    }

    /// What a frame the PyroWave decoder could not turn into a picture costs the stream.
    fn failed(&mut self, failure: Failure) -> DecodeStatus {
        let counters = &self.shared.counters;
        match failure {
            Failure::Frame(error) => {
                eprintln!("nightjar: PyroWave: {error}");
                counters.decode_errors.fetch_add(1, Ordering::Relaxed);
                DecodeStatus::NeedIdr
            }
            Failure::Loss(error) => {
                eprintln!("nightjar: PyroWave: {error}");
                counters.decode_errors.fetch_add(1, Ordering::Relaxed);
                self.lost = true;
                DecodeStatus::NeedIdr
            }
            Failure::NoPlanes => {
                if counters.replaced.fetch_add(1, Ordering::Relaxed) == 0 {
                    eprintln!(
                        "nightjar: PyroWave: every GPU plane set is waiting to be shown, dropping the frame (counted, not repeated)"
                    );
                }
                DecodeStatus::Ok
            }
            Failure::Device(error) => {
                eprintln!("nightjar: PyroWave GPU decode failed: {error}");
                counters.decode_errors.fetch_add(1, Ordering::Relaxed);
                self.pyrowave_failed = true;
                self.shared.notify(pyrowave_gpu_failed(&error));
                DecodeStatus::NeedIdr
            }
        }
    }

    /// PyroWave decodes on the GPU with the SDK, into planes on this device.
    pub fn with_gpu_decoder(mut self, device: Option<GpuDevice>) -> Self {
        self.gpu = device;
        self
    }

    /// PyroWave decodes the blocks of a frame while they arrive (`Settings::early_decode`).
    pub fn with_early_decode(mut self, early: bool) -> Self {
        self.early = early;
        self
    }

    /// Which streams the built-in hardware decoders may take from FFmpeg where a native rung can
    /// run (`Settings::native_decoding`, subject to the `NIGHTJAR_NATIVE_DECODER` override).
    pub fn with_native_decoding(mut self, native_decoding: NativeDecoding) -> Self {
        self.native_decoding = native_decoding;
        self
    }

    /// Whether a stream that gains from it holds the AMD GPU's clocks
    /// (`Settings::amd_stable_clocks`, subject to `NIGHTJAR_AMD_STABLE_CLOCKS`).
    #[cfg(target_os = "linux")]
    pub fn with_stable_clocks(mut self, stable_clocks: bool) -> Self {
        self.stable_clocks = stable_clocks;
        self
    }

    /// VAAPI pictures go to the presenter as DMA-BUFs, which it imports into its textures.
    pub fn with_dmabuf(mut self, dmabuf: bool) -> Self {
        self.dmabuf = dmabuf;
        self
    }

    /// VAAPI pictures go straight onto a display plane as DMA-BUFs (`kms_scanout`).
    pub fn with_kms_planes(mut self, kms_planes: bool) -> Self {
        self.kms_planes = kms_planes;
        self
    }

    pub fn with_metal_renderer(mut self, metal_renderer: bool) -> Self {
        self.metal_renderer = metal_renderer;
        self
    }

    pub fn with_gpu_renderer(mut self, gpu_renderer: bool) -> Self {
        self.gpu_renderer = gpu_renderer;
        self
    }

    pub fn with_device(mut self, device: media::DeviceRef) -> Self {
        self._device = device;
        self
    }

    /// The presenter could not show this decoder's pictures (`Shared::present_refused`): a
    /// hardware decoder gives way as one FFmpeg refused does, to the next backend or software,
    /// and software ends the stream saying why. Pictures ready before this decoder was installed
    /// say nothing about it. Returns whether it acted.
    fn presenter_refused(&mut self) -> bool {
        let ready_us = self.shared.present_refused.swap(0, Ordering::Relaxed);
        if ready_us == 0 || ready_us < self.installed_us {
            return false;
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.vt_direct.is_some() {
            self.fallback_from_vt_direct("its pictures cannot be shown");
            return true;
        }
        #[cfg(windows)]
        if self.d3d12_direct.is_some() {
            self.fallback_from_d3d12_direct("its pictures cannot be shown");
            return true;
        }
        #[cfg(target_os = "linux")]
        if self.v4l2_direct.is_some() {
            self.fallback_from_v4l2_direct("its pictures cannot be shown");
            return true;
        }
        #[cfg(target_os = "linux")]
        if self.vaapi_direct.is_some() {
            self.fallback_from_vaapi_direct("its pictures cannot be shown");
            return true;
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        if self.vk_direct.is_some() {
            self.fallback_from_vk_direct("its pictures cannot be shown");
            return true;
        }
        let Some(backend) = self.decoder.as_ref().map(|decoder| decoder.hardware) else {
            return false;
        };
        if backend == Hardware::None {
            eprintln!(
                "nightjar: the software decoder's pictures cannot be shown either; ending the stream"
            );
            self.shared.notify(Notice::DecoderFailed(
                crate::strings::tr(PICTURES_UNSHOWN).to_owned(),
            ));
        } else {
            eprintln!(
                "nightjar: {}'s pictures cannot be shown; trying the next decoder",
                backend.label()
            );
            self.replace_refused(backend);
        }
        true
    }

    fn try_prime(&self) -> bool {
        !self.prime_refused && crate::kms::prime_for_stream(self.kms_planes)
    }

    fn after_refusal(&mut self, attempt: Attempt, format: u32) -> Vec<Hardware> {
        if attempt == Attempt::Prime {
            self.prime_refused = true;
            // Release the request decoder before asking M2M to open the device.
            self.decoder = None;
        } else {
            self.refused.push((attempt.backend(), format));
        }
        let mut rest: Vec<_> = attempt
            .after(self.hardware.order())
            .into_iter()
            .filter(|&backend| !self.refused.contains(&(backend, format)))
            .collect();
        // Vulkan video stood in for VAAPI, whose pictures could not be mapped: VAAPI decodes the
        // stream, through memory, before the decoders after both and before software.
        if stood_in_for_vaapi(attempt.backend(), self.stands_in.take(), format)
            && !self.refused.contains(&(Hardware::Vaapi, format))
        {
            rest.insert(0, Hardware::Vaapi);
        }
        rest
    }

    /// FFmpeg took the `refused` backend to software (`media::VideoDecoder::refused`): says so,
    /// and opens the next backend of the order that opens, or the software decoder after them,
    /// so the stream never decodes in software under a hardware decoder's name, nor fails every
    /// frame (AV1) while another decoder could decode it.
    fn replace_refused(&mut self, refused: Hardware) {
        #[cfg(target_os = "linux")]
        drop(self.clock_hold.take());
        self.shared.clear_vt_decoder();
        let setup = self.setup.expect("decoder setup precedes frames");
        let attempt = self
            .decoder
            .as_ref()
            .map_or(Attempt::Backend(refused), Attempt::of);
        let rest = self.after_refusal(attempt, setup.format);
        let codec = codec_of(&setup);
        let hardware = if rest.is_empty() {
            Err("no other hardware decoder".to_owned())
        } else {
            media::VideoDecoder::open_stream(
                codec,
                self.pictures(&setup),
                rest,
                setup.chroma_packing != 0,
                self.try_prime(),
                log_unavailable,
            )
        };
        let (opened, now) = match hardware {
            Ok(decoder) => {
                let now = trf(
                    "{} cannot decode this stream. Now decoding with {}.",
                    &[&attempt.label(), &decoder.hardware.label()],
                );
                (Ok(decoder), now)
            }
            Err(error) if setup.chroma_packing != 0 => {
                // The software decoder cannot unpack the layout (setup refuses it the same way).
                eprintln!(
                    "nightjar: after {} refused the packed 4:4:4 stream: {error}; no software decoder can show it",
                    attempt.label()
                );
                self.decoder = None;
                self.shared.notify(Notice::DecoderFailed(
                    crate::strings::tr(PACKED_NEEDS_HARDWARE).to_owned(),
                ));
                return;
            }
            Err(error) => {
                eprintln!(
                    "nightjar: after {} refused the stream: {error}",
                    attempt.label()
                );
                let now = trf(
                    "{} cannot decode this stream. Now decoding in software.",
                    &[&attempt.label()],
                );
                (
                    media::VideoDecoder::open(codec, Hardware::None, self.software_threads, false),
                    now,
                )
            }
        };
        self.decoder = None;
        bump_decoder_generation();
        match opened {
            Ok(decoder) => {
                self.shared.notify(taken_over(decoder.hardware, now));
                self.install(decoder, &setup);
            }
            Err(error) => {
                self.shared.notify(Notice::DecoderFailed(trf(
                    "{} cannot decode this stream, and no other decoder opens: {}",
                    &[&attempt.label(), &error],
                )));
            }
        }
    }
}

/// The toast for NVDEC pictures that go through memory to the GPU renderer because CUDA's copy into
/// its Vulkan images could not be set up or failed; the reason, in English, is in the log.
const CUDA_FALLBACK_TOAST: &str = crate::strings::en(
    "NVDEC pictures can’t be copied into the renderer’s images on the graphics card, so each one goes through memory, which takes longer. The log says why.",
);

/// The end of a stream whose packed 4:4:4 has no hardware decoder.
const PACKED_NEEDS_HARDWARE: &str = crate::strings::en("This device can’t play 4:4:4 video.");

/// The end of a stream no decoder opens for: the setup's failure, which the failed start shows.
fn no_decoder(shared: &Shared, error: &dyn std::fmt::Display) {
    eprintln!("nightjar: no video decoder opens for the stream: {error}");
    shared.notify(Notice::DecoderFailed(
        crate::strings::tr("This device can’t play this video.").to_owned(),
    ));
}

/// The end of a stream whose pictures the presenter could not show from any decoder, software last.
const PICTURES_UNSHOWN: &str = crate::strings::en("This device stopped showing video.");

const NATIVE_FALLBACK: &str =
    crate::strings::en("The native decoder cannot decode this stream. Now decoding with FFmpeg.");

#[cfg(any(target_os = "linux", windows))]
fn announce_native_fallback(shared: &Shared) {
    shared.native_fallback.store(true, Ordering::Relaxed);
    shared.notify(Notice::NativeFallback(
        crate::strings::tr(NATIVE_FALLBACK).to_owned(),
    ));
}

/// Tells the player once per process when the GPU check in `Automatic` leaves a codec to FFmpeg.
#[cfg(target_os = "linux")]
fn say_native_check_failed(shared: &Shared, rung: &str, key: &native_check::Key, why: &str) {
    shared.native_fallback.store(true, Ordering::Relaxed);
    if !native_check::first_told(key) {
        return;
    }
    eprintln!(
        "nightjar: {rung}: the GPU check failed for {:?} ({why}); falling back to FFmpeg",
        key.codec
    );
    shared.notify(Notice::NativeFallback(
        crate::strings::tr(NATIVE_FALLBACK).to_owned(),
    ));
}

/// The notice that a decoder on `hardware` took the stream over, in the words of `text`.
fn taken_over(hardware: Hardware, text: String) -> Notice {
    if hardware == Hardware::None {
        Notice::DecoderFallback(text)
    } else {
        Notice::DecoderChanged(text)
    }
}

/// Says once in a toast when `decoder`'s NVDEC pictures went through memory instead of CUDA's copy.
fn say_cuda_fallback(shared: &Shared, decoder: &mut media::VideoDecoder) {
    if decoder.take_cuda_fallback().is_some() {
        shared.notify(Notice::DecoderChanged(
            crate::strings::tr(CUDA_FALLBACK_TOAST).to_owned(),
        ));
    }
}

impl Decoder {
    fn setup_with_notice(&mut self, setup: &VideoSetup, notify_failure: bool) -> Result<(), i32> {
        self.shared.clear_vt_decoder();
        self.setup = Some(*setup);
        #[cfg(target_os = "linux")]
        drop(self.clock_hold.take());
        self.generation = super::decoder_cache::generation();
        self.pool_waiting = pool_waiting(
            self.shared.host_times.load(Ordering::Relaxed),
            self.shared.queue_limit,
            setup.fps.max(1) as u32,
        );
        if setup.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
            let (width, height) = (setup.width as usize, setup.height as usize);
            let chroma444 = setup.format & VIDEO_FORMAT_MASK_YUV444 != 0;
            let ten_bit = setup.format & VIDEO_FORMAT_MASK_10BIT != 0;
            let slots = {
                // The presenter holds the shown picture's plane set while it draws the planes into the back buffer.
                #[cfg(windows)]
                {
                    super::direct_planes::plane_sets(self.shared.queue_limit)
                }
                #[cfg(not(windows))]
                {
                    self.shared.queue_limit + 2
                }
            };
            let key = super::decoder_cache::PyroWaveKey {
                width,
                height,
                chroma444,
                ten_bit,
                gpu: self.gpu.is_some(),
                device: self.gpu.map_or(0, |device| device.0 as usize),
                slots,
            };
            super::decoder_cache::only_pyrowave();
            let (created, reused) = match super::decoder_cache::take_pyrowave(key) {
                Some((mut decoder, name)) => {
                    decoder.flush();
                    eprintln!(
                        "nightjar: reusing the PyroWave decoder of the last stream for {width}x{height} ({}), flushed",
                        if chroma444 { "4:4:4" } else { "4:2:0" }
                    );
                    (Ok((decoder, name)), true)
                }
                None => (
                    match self.gpu {
                        Some(device) => gpu_pyrowave(device, setup, slots)
                            .map(|decoder| {
                                (
                                    decoder,
                                    if cfg!(pyrowave_metal) {
                                        "PyroWave (Metal, zero-copy)"
                                    } else if cfg!(target_os = "macos") {
                                        "PyroWave (GPU decode, SDK, KosmicKrisp, planes read back)"
                                    } else {
                                        "PyroWave (GPU decode, SDK)"
                                    }
                                    .to_owned(),
                                )
                            })
                            .or_else(|error| {
                                mac_cpu_instead(&error, width, height, chroma444)
                                    .map(|(decoder, name)| (decoder, name.to_owned()))
                                    .ok_or(error)
                            })
                            .map_err(|error| pyrowave_gpu_failed(&error)),
                        None => super::pyrowave::Pyrowave::cpu(width, height, chroma444)
                            .map(|decoder| (decoder, "PyroWave (Rust, GPU wavelets)".to_owned()))
                            .map_err(|error| Notice::DecoderFallback(error.into())),
                    },
                    false,
                ),
            };
            return match created {
                Ok((decoder, name)) => {
                    self.pyrowave = Some(decoder);
                    if !reused && name == MAC_CPU_INSTEAD {
                        self.shared.notify(Notice::DecoderFallback(crate::strings::tr("PyroWave GPU decoding did not start on this Mac, so the processor decodes this stream.").to_owned()));
                    }
                    self.shared.set_decoder(name, None);
                    Ok(())
                }
                Err(notice) => {
                    if notify_failure || !matches!(notice, Notice::DecoderFailed(_)) {
                        self.shared.notify(notice);
                    }
                    Err(-1)
                }
            };
        }
        if setup.chroma_packing != 0 && self.hardware == Hardware::None {
            eprintln!("nightjar: packed 4:4:4 needs a hardware decoder, and the stream has none");
            if notify_failure {
                self.shared.notify(Notice::DecoderFailed(
                    crate::strings::tr(PACKED_NEEDS_HARDWARE).to_owned(),
                ));
            }
            return Err(-1);
        }
        // Packed 4:4:4 is not a plain VideoToolbox surface: `direct_eligible`
        // refuses it (as it refuses packing for every format), so say so visibly,
        // once per stream, and let FFmpeg's packed path decode it. Native unpacked
        // 4:4:4 instead enters the rung on either presenter renderer: VideoToolbox
        // delivers it biplanar, the Metal presenter draws SDR on `"metal"` and the
        // plane shader draws every transfer on `"gpu"` — the renderer a 4:4:4
        // stream is given, kept so its FFmpeg/software fallback (which presents
        // 4:4:4 only there) still works (`macos_vt::vt_rung_admits`).
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if super::macos_vt::vt_rung_admits(self.metal_renderer, self.gpu_renderer, setup.format)
            && !self.vt_direct_refused
            && setup.format & VIDEO_FORMAT_MASK_YUV444 != 0
            && setup.chroma_packing != 0
            && self.hardware != Hardware::None
            && super::macos_vt::vt_direct_enabled()
            && !self.vt_packed444_noted
        {
            self.vt_packed444_noted = true;
            eprintln!(
                "nightjar: packed 4:4:4 is not a plain VideoToolbox surface; FFmpeg decodes packed 4:4:4 for this stream"
            );
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if super::macos_vt::vt_rung_admits(self.metal_renderer, self.gpu_renderer, setup.format)
            && !self.vt_direct_refused
            && let Some(vt_codec) = super::macos_vt::direct_eligible(
                setup.format,
                setup.chroma_packing,
                self.hardware == Hardware::None,
                super::macos_vt::vt_direct_enabled(),
            )
        {
            let name = format!("{} videotoolbox (direct)", vt_codec.label());
            self.install_native(&name, Some(super::macos_vt::VtAcceleration::Unknown));
            self.vt_direct = Some(macos_vt_direct::VtDirect::new(
                vt_codec,
                *setup,
                Arc::clone(&self.shared),
            ));
            return Ok(());
        }
        // Several native backends can be eligible on Linux. A rejected one must
        // return to FFmpeg, not install another native decoder in the middle of
        // fallback (which expects a populated FFmpeg slot).
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        let native = native_for_format(
            native_decoding_for(self.native_decoding),
            setup.format,
            setup.chroma_packing != 0,
        );
        // Display planes take FFmpeg's frames only (`kms_scanout`).
        #[cfg(target_os = "linux")]
        let native =
            if self.v4l2_refused || self.vk_refused || self.vaapi_refused || self.kms_planes {
                NativeDecoding::Off
            } else {
                native
            };
        #[cfg(windows)]
        let native = if self.d3d12_refused {
            NativeDecoding::Off
        } else {
            native
        };

        // Native D3D12VA (Windows): only when native decoders are enabled (the
        // `native_decoding` setting, with `NIGHTJAR_NATIVE_DECODER=1` forcing on and `=0`
        // forcing off — the same switch as the Vulkan rung below), and only for the
        // 4:2:0 unpacked streams the session
        // opens, and only once the presenter can show its pictures — it waits each
        // lease's fence, opens the shared handle on the presenter D3D11 device and
        // copies slice 0 into the video texture (`upload_d3d12`;
        // `d3d12_direct::d3d12_presenter_wired`, and this pipeline built with that
        // device — on Windows `Hardware::D3d11` carries the presenter's `ID3D11Device`,
        // whose DXGI adapter the session decodes on). An otherwise-eligible stream that
        // cannot run refuses here, visibly, and takes the ladder below; nothing decodes
        // on the GPU then. This rung precedes the Vulkan one because that rung's
        // presenter is not wired on Windows, so it never opens here.
        #[cfg(windows)]
        {
            use crate::native_decode::Codec as NativeCodec;
            let native_codec = match codec_of(setup) {
                media::Codec::H264 => NativeCodec::H264,
                media::Codec::Hevc => NativeCodec::Hevc,
                media::Codec::Av1 => NativeCodec::Av1,
            };
            let ten_bit = setup.format & VIDEO_FORMAT_MASK_10BIT != 0;
            let chroma444 = setup.format & VIDEO_FORMAT_MASK_YUV444 != 0;
            let d3d11 = match self.hardware {
                Hardware::D3d11(raw) => raw,
                _ => std::ptr::null_mut(),
            };
            let presenter_ready = d3d12_direct::d3d12_presenter_wired() && !d3d11.is_null();
            if d3d12_direct::rung_eligible(
                native == NativeDecoding::On,
                native_codec,
                ten_bit,
                chroma444,
                setup.chroma_packing,
                self.d3d12_refused,
                presenter_ready,
            ) {
                let driver =
                    d3d12_direct::D3d12Direct::new(*setup, Arc::clone(&self.shared), d3d11);
                if self.setup_if_preparation_blocked(
                    driver.pending_device.as_ref(),
                    setup,
                    notify_failure,
                )? {
                    return Ok(());
                }
                // The session opens on the first access unit in `d3d12_direct`; the name
                // is already the native decoder's.
                let name = match native_codec {
                    NativeCodec::Hevc => "hevc d3d12va (direct)",
                    NativeCodec::Av1 => "av1 d3d12va (direct)",
                    _ => "h264 d3d12va (direct)",
                };
                self.install_native(name, None);
                self.d3d12_direct = Some(driver);
                return Ok(());
            }
            if native == NativeDecoding::On
                && matches!(
                    native_codec,
                    NativeCodec::H264 | NativeCodec::Hevc | NativeCodec::Av1
                )
                && (!ten_bit || matches!(native_codec, NativeCodec::Hevc | NativeCodec::Av1))
                && !chroma444
                && setup.chroma_packing == 0
                && !self.d3d12_refused
            {
                if d3d12_direct::d3d12_presenter_wired() {
                    eprintln!(
                        "nightjar: native D3D12VA decoder requested but this renderer has no Direct3D 11 device to decode beside; falling back to FFmpeg"
                    );
                } else {
                    eprintln!(
                        "nightjar: native D3D12VA decoder requested but the presenter cannot show native D3D12VA pictures on this platform; falling back to FFmpeg"
                    );
                }
            }
        }
        // Native VA-API (Linux) comes first, as VA-API does for FFmpeg (`Hardware::order`), and
        // on the same render node. It is for the renderer that imports DMA-BUFs, which takes 8-bit
        // 4:2:0; the GPU renderer has the Vulkan rung below.
        #[cfg(target_os = "linux")]
        if native != NativeDecoding::Off
            && matches!(self.hardware, Hardware::Auto(..) | Hardware::Vaapi)
            && ffmpeg::exports_dmabuf(self.dmabuf, false, setup)
        {
            let codec = native_common::native_codec_of(setup);
            let node = media::vaapi_node(self.hardware).minor();
            let allowed = match native {
                NativeDecoding::Off => false,
                NativeDecoding::On => {
                    if vaapi_direct::device_decodes(node, codec) {
                        true
                    } else {
                        eprintln!(
                            "nightjar: native VA-API not eligible for {:?}: the device has no VA driver of its own that decodes it; using FFmpeg",
                            codec
                        );
                        false
                    }
                }
                NativeDecoding::Automatic => {
                    match vaapi_direct::device_decodes_right(node, codec) {
                        Ok(()) => true,
                        Err(vaapi_direct::CheckFailure::Ineligible(why)) => {
                            eprintln!(
                                "nightjar: native VA-API not eligible for {:?}: {why}; using FFmpeg",
                                codec
                            );
                            false
                        }
                        Err(vaapi_direct::CheckFailure::Failed(why)) => {
                            say_native_check_failed(
                                &self.shared,
                                "native VA-API",
                                &vaapi_direct::check_key(node, codec),
                                &why,
                            );
                            false
                        }
                    }
                }
            };
            if allowed {
                self.install_native(vaapi_direct::decoder_name(codec), None);
                self.vaapi_direct = Some(vaapi_direct::VaapiDirect::new(
                    *setup,
                    Arc::clone(&self.shared),
                    node,
                    self.pool_waiting,
                ));
                return Ok(());
            }
        }
        // Native V4L2 M2M (Linux): only when native decoders are enabled (the
        // `native_decoding` setting, with `NIGHTJAR_NATIVE_DECODER=1` forcing on and `=0`
        // forcing off — the same switch as the Vulkan rung below), and only for 8-bit
        // 4:2:0 unpacked H.264/HEVC
        // (the session opens no other codec — AV1 refuses visibly below — and the EGL
        // importer takes NV12 layers only, so 10-bit P010 refuses visibly too), only
        // when a probe finds a V4L2 decoder node offering the codec, and only once the
        // presenter can import its pictures (`v4l2_direct::presenter_wired`, and this
        // pipeline built with DMA-BUF presentation — the OpenGL renderer; the Vulkan
        // rung's GPU renderer is the mutually exclusive other case, so this rung
        // precedes it and never both open). An otherwise-eligible stream that cannot
        // run refuses here, visibly, and takes the ladder below; nothing decodes on
        // the device then. Fallback re-enters setup with `v4l2_refused` set, so the
        // rung never reopens this stream.
        #[cfg(target_os = "linux")]
        {
            use crate::native_decode::Codec as NativeCodec;
            let native_codec = match codec_of(setup) {
                media::Codec::H264 => NativeCodec::H264,
                media::Codec::Hevc => NativeCodec::Hevc,
                media::Codec::Av1 => NativeCodec::Av1,
            };
            let ten_bit = setup.format & VIDEO_FORMAT_MASK_10BIT != 0;
            let chroma444 = setup.format & VIDEO_FORMAT_MASK_YUV444 != 0;
            let shape = matches!(native_codec, NativeCodec::H264 | NativeCodec::Hevc)
                && !ten_bit
                && !chroma444
                && setup.chroma_packing == 0
                && !self.v4l2_refused
                && self.dmabuf
                && matches!(self.hardware, Hardware::Auto(..));
            // V4L2 and Vulkan require explicit opt-in until hardware validation.
            use crate::native_decode::v4l2_decode::{PIX_FMT_NV12, find_device};
            let node = (native == NativeDecoding::On && shape)
                .then(|| {
                    #[cfg(test)]
                    if let Some(node) = self.v4l2_test_node.clone() {
                        return Some(node);
                    }
                    find_device(native_codec, PIX_FMT_NV12).ok()
                })
                .flatten();
            let device_found = node.is_some();
            if v4l2_direct::rung_eligible(
                native == NativeDecoding::On,
                native_codec,
                ten_bit,
                chroma444,
                setup.chroma_packing,
                self.v4l2_refused,
                v4l2_direct::presenter_wired() && self.dmabuf,
                device_found,
                matches!(self.hardware, Hardware::Auto(..)),
            ) {
                // The session opens on the first access unit in `v4l2_direct`; the
                // name is already the native decoder's.
                self.install_native(v4l2_direct::decoder_name(native_codec), None);
                self.v4l2_direct = Some(v4l2_direct::V4l2Direct::new(
                    *setup,
                    Arc::clone(&self.shared),
                    node.expect("eligible V4L2 node"),
                ));
                return Ok(());
            }
            let vk_gpu_present = matches!(self.hardware, Hardware::Auto(gpu, _) | Hardware::Vulkan(gpu) if !gpu.is_null());
            let vk_next = vk_direct::rung_eligible(
                native == NativeDecoding::On,
                native_codec,
                ten_bit,
                chroma444,
                setup.chroma_packing,
                self.vk_refused,
                vk_direct::presenter_wired() && vk_gpu_present,
            );
            if native == NativeDecoding::On
                && !self.v4l2_refused
                && !vk_next
                && setup.chroma_packing == 0
                && !chroma444
            {
                if native_codec == NativeCodec::Av1 {
                    eprintln!(
                        "nightjar: native V4L2 decoder requested but AV1 is not supported by it (H.264/HEVC only); falling back to FFmpeg"
                    );
                } else if ten_bit {
                    eprintln!(
                        "nightjar: native V4L2 decoder requested but this stream is 10-bit and the DMA-BUF importer takes NV12 pictures only; falling back to FFmpeg"
                    );
                } else if !self.dmabuf {
                    eprintln!(
                        "nightjar: native V4L2 decoder requested but this renderer does not import DMA-BUF pictures ({}); falling back to FFmpeg",
                        if v4l2_direct::presenter_wired() {
                            "the GPU renderer has no EGL DMA-BUF import"
                        } else {
                            "the presenter cannot import native V4L2 pictures on this platform"
                        }
                    );
                } else if !matches!(self.hardware, Hardware::Auto(..)) {
                    eprintln!(
                        "nightjar: native V4L2 decoder requested but a specific hardware decoder was requested, which the native rung does not override; falling back to FFmpeg"
                    );
                } else if !device_found {
                    eprintln!(
                        "nightjar: native V4L2 decoder requested but no V4L2 M2M decoder node offers this codec as NV12; falling back to FFmpeg"
                    );
                }
            }
        }
        // Native Vulkan Video: only when native decoders are enabled (the
        // `native_decoding` setting, with `NIGHTJAR_NATIVE_DECODER=1` forcing on and `=0`
        // forcing off), for unpacked
        // 4:2:0 H.264/HEVC/AV1 at 8 or 10 bits — 10-bit is admitted wherever the presenter
        // matrix accepts the session's two-plane depth (`vk_direct::rung_eligible` no
        // longer gates on depth; the session probe refuses visibly where the driver does
        // not offer the format); HLG pictures are accepted in the rung — each
        // picture's meta carries its parsed transfer, which the presenter routes
        // to its HLG draws — and only once the presenter can sample the session's
        // images on the renderer's Vulkan
        // device (`vk_direct::presenter_wired`, and this pipeline built with that device —
        // `Hardware::Auto`/`Vulkan` carry the SDL GPU device on Linux). An
        // otherwise-eligible stream that cannot run refuses here, visibly, and takes
        // the FFmpeg ladder below; nothing decodes on the GPU then.
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        {
            use crate::native_decode::Codec as NativeCodec;
            let native_codec = match codec_of(setup) {
                media::Codec::H264 => NativeCodec::H264,
                media::Codec::Hevc => NativeCodec::Hevc,
                media::Codec::Av1 => NativeCodec::Av1,
            };
            let supported = matches!(
                native_codec,
                NativeCodec::H264 | NativeCodec::Hevc | NativeCodec::Av1
            );
            let ten_bit = setup.format & VIDEO_FORMAT_MASK_10BIT != 0;
            let chroma444 = setup.format & VIDEO_FORMAT_MASK_YUV444 != 0;
            let gpu = match self.hardware {
                Hardware::Auto(gpu, _) | Hardware::Vulkan(gpu) => gpu,
                _ => std::ptr::null_mut(),
            };
            let presenter_ready = vk_direct::presenter_wired() && !gpu.is_null();
            let eligible = vk_direct::rung_eligible(
                true,
                native_codec,
                ten_bit,
                chroma444,
                setup.chroma_packing,
                self.vk_refused,
                presenter_ready,
            );
            if native == NativeDecoding::On && eligible {
                // The session (and its mode) opens on the first access unit in
                // `vk_direct`; the name is already the native decoder's.
                let name = match native_codec {
                    NativeCodec::Hevc => "hevc native vulkan (direct)",
                    NativeCodec::Av1 => "av1 native vulkan (direct)",
                    _ => "h264 native vulkan (direct)",
                };
                self.install_native(name, None);
                self.vk_direct = Some(vk_direct::VkDirect::new(
                    *setup,
                    Arc::clone(&self.shared),
                    gpu,
                    self.pool_waiting,
                ));
                return Ok(());
            }
            if native == NativeDecoding::On
                && supported
                && !chroma444
                && setup.chroma_packing == 0
                && !self.vk_refused
            {
                if vk_direct::presenter_wired() {
                    eprintln!(
                        "nightjar: native Vulkan video decoder requested but this renderer has no GPU Vulkan device to decode on; falling back to FFmpeg"
                    );
                } else {
                    eprintln!(
                        "nightjar: native Vulkan video decoder requested but the presenter cannot sample native Vulkan pictures on this platform; falling back to FFmpeg"
                    );
                }
            }
        }
        self.setup_ffmpeg(setup, notify_failure)
    }

    /// The preceding stream left a driver call in flight. Open FFmpeg before the
    /// first frame arrives so it can use that IDR without asking for another.
    #[cfg(any(windows, all(test, target_os = "linux")))]
    fn setup_if_preparation_blocked<T>(
        &mut self,
        pending: Option<&preparation::Preparation<T>>,
        setup: &VideoSetup,
        notify_failure: bool,
    ) -> Result<bool, i32> {
        if !matches!(pending, Some(preparation::Preparation::Blocked)) {
            return Ok(false);
        }
        #[cfg(windows)]
        {
            self.d3d12_refused = true;
        }
        eprintln!(
            "nightjar: earlier D3D12 device preparation still running, falling back to FFmpeg"
        );
        self.setup_ffmpeg(setup, notify_failure)?;
        announce_native_fallback(&self.shared);
        Ok(true)
    }

    fn setup_ffmpeg(&mut self, setup: &VideoSetup, notify_failure: bool) -> Result<(), i32> {
        let codec = codec_of(setup);
        let pictures = self.pictures(setup);
        let order = self.hardware.order();
        #[cfg(target_os = "linux")]
        let vaapi_first = order.first() == Some(&Hardware::Vaapi);
        let request = super::decoder_cache::MediaKey {
            codec,
            requested: self.hardware,
            opened: self.hardware,
            format: setup.format,
            width: setup.width,
            height: setup.height,
            chroma_packing: setup.chroma_packing,
            pictures,
            threads: self.software_threads,
        };
        super::decoder_cache::only_media();
        if let Some(mut decoder) = super::decoder_cache::take_media(request, &order) {
            decoder.flush();
            eprintln!(
                "nightjar: reusing the {} decoder of the last stream for this one, flushed",
                decoder.name
            );
            self.reused = true;
            self.install(decoder, setup);
            return Ok(());
        }
        let opened = match self.hardware {
            Hardware::None => {
                media::VideoDecoder::open(codec, Hardware::None, self.software_threads, false)
            }
            _ => {
                // Backends FFmpeg took to software for this stream before are not tried again.
                let any = !order.is_empty();
                let order: Vec<_> = order
                    .into_iter()
                    .filter(|&backend| !self.refused.contains(&(backend, setup.format)))
                    .collect();
                if any && order.is_empty() && setup.chroma_packing == 0 {
                    // Every hardware decoder gave way to software this stream, which was said then.
                    return match media::VideoDecoder::open(
                        codec,
                        Hardware::None,
                        self.software_threads,
                        false,
                    ) {
                        Ok(decoder) => {
                            self.install(decoder, setup);
                            Ok(())
                        }
                        Err(e) => {
                            if notify_failure {
                                no_decoder(&self.shared, &e);
                            }
                            Err(-1)
                        }
                    };
                }
                media::VideoDecoder::open_stream(codec, pictures, order, setup.chroma_packing != 0, self.try_prime(), log_unavailable).or_else(|e| {
                    if setup.chroma_packing != 0 {
                        return Err(e);
                    }
                    eprintln!("nightjar: hardware decoding unavailable: {e}; decoding in software");
                    self.shared.notify(Notice::DecoderFallback(crate::strings::tr("Hardware decoding is unavailable for this stream. Now decoding in software.").to_owned()));
                    media::VideoDecoder::open(codec, Hardware::None, self.software_threads, false)
                })
            }
        };
        match opened {
            Ok(decoder) => {
                #[cfg(target_os = "linux")]
                if vaapi_first {
                    self.say_vaapi_left_out(codec, pictures, setup.format, decoder.hardware);
                }
                self.install(decoder, setup);
                Ok(())
            }
            Err(e) => {
                if notify_failure {
                    no_decoder(&self.shared, &e);
                }
                Err(-1)
            }
        }
    }

    /// Says once a stream that `now` decodes it because VA-API got the check picture wrong
    /// (`media::picture_check`). Software says so itself.
    #[cfg(target_os = "linux")]
    fn say_vaapi_left_out(
        &mut self,
        codec: media::Codec,
        pictures: media::Pictures,
        format: u32,
        now: Hardware,
    ) {
        let vaapi = (Hardware::Vaapi, format);
        if matches!(now, Hardware::None | Hardware::Vaapi)
            || self.refused.contains(&vaapi)
            || !media::picture_check::left_out(codec, pictures)
        {
            return;
        }
        self.refused.push(vaapi);
        self.shared.notify(taken_over(
            now,
            trf(
                "{} cannot decode this stream. Now decoding with {}.",
                &[&Hardware::Vaapi.label(), &now.label()],
            ),
        ));
    }
}

impl VideoDecoder for Decoder {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        // Only here, once a session: a decoder opened again finds the rate the stream has by then.
        self.shared
            .fps_millihz
            .store(setup.fps.max(1) as u32 * 1000, Ordering::Relaxed);
        self.setup_with_notice(setup, true)
    }

    fn wants_early_chunks(&self) -> bool {
        self.early
    }

    fn recovers_with_rfi(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.vt_direct.is_some() {
            return recovers_with_rfi(Some(Hardware::VideoToolbox));
        }
        // A V4L2 driver follows the references by itself and does not say when one is missing.
        #[cfg(target_os = "linux")]
        if self.v4l2_direct.is_some() {
            return false;
        }
        // The other native decoders have none installed here and recover: they follow the
        // references themselves and ask for a key frame when one they need is missing. Only HEVC
        // and AV1 streams ask for it (`connect::video_capabilities`).
        recovers_with_rfi(self.decoder.as_ref().map(|decoder| decoder.hardware))
    }

    fn chunk(&mut self, first: bool, flags: u32, payload: &[u8]) {
        if let Some(decoder) = &mut self.pyrowave {
            let start = session::now_us();
            decoder.chunk(first, flags, payload);
            self.shared
                .counters
                .early_us_total
                .fetch_add(session::now_us() - start, Ordering::Relaxed);
        }
    }

    fn chunks(&mut self, chunks: &[session::VideoChunk<'_>]) -> i32 {
        if let Some(decoder) = &mut self.pyrowave {
            let start = session::now_us();
            decoder.chunks(chunks);
            self.shared
                .counters
                .early_us_total
                .fetch_add(session::now_us() - start, Ordering::Relaxed);
        }
        chunks.len() as i32
    }

    /// PyroWave frames decode on their own, so one that a newer frame is already queued behind
    /// can go undecoded: a decoder slower than the stream then shows fewer frames, each of them
    /// fresh, where it would show every frame late.
    fn intra_only(&self) -> bool {
        self.pyrowave
            .as_ref()
            .is_some_and(|decoder| decoder.skips_frames())
    }

    fn skip(&mut self, frame: &Frame) {
        // The frame arrived: the host's timing and the bitrate count it as they count a decoded one.
        self.shared
            .counters
            .count_host_latency(frame.host_processing_latency);
        self.shared
            .counters
            .video_bytes
            .fetch_add(frame.data().len() as u64, Ordering::Relaxed);
        if let Some(decoder) = &mut self.pyrowave {
            decoder.skip(frame.data());
        }
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        self.lost = false;
        self.last_d3d11_removal = media::D3d11Removal::None;
        self.skip_after_frame = false;
        self.shared
            .frame_sizes
            .note(frame.number, frame.data().len());
        let status = self.submit_decode_step(frame);
        let decoded_now = self.shared.counters.decoded.load(Ordering::Relaxed);
        let decoded = decoded_now != self.last_seen_decoded;
        self.last_seen_decoded = decoded_now;
        let removed = std::mem::take(&mut self.last_d3d11_removal);
        if !std::mem::take(&mut self.skip_after_frame) {
            self.after_frame_checked(
                decoded,
                status == DecodeStatus::NeedIdr,
                removed,
                session::now_us(),
            );
        }
        status
    }

    fn cleanup(&mut self) {
        #[cfg(target_os = "linux")]
        drop(self.clock_hold.take());
        self.shared.clear_vt_decoder();
        if let Some(summary) = self
            .pyrowave
            .as_ref()
            .and_then(|decoder| decoder.stage_summary())
        {
            eprintln!("nightjar: PyroWave decode stages {summary}");
        }
        for line in self
            .pyrowave
            .as_ref()
            .map(super::pyrowave::Pyrowave::gpu_report)
            .unwrap_or_default()
        {
            eprintln!("nightjar: {line}");
        }
        // A reconnect follows this stream, and no decoder failure ended it: keep what is safe to
        // keep for the next session (`decoder_cache`), which flushes it before its first frame.
        // A decoder that failed since its last picture is not kept, even below the retry's
        // threshold: a stream can end into a reconnect while frames fail.
        let keep =
            self.shared.keep_decoder.load(Ordering::Relaxed) && self.failing == Failing::default();
        if let (true, Some(setup)) = (keep, self.setup) {
            if let Some(decoder) = self.decoder.take() {
                // M2M driver queues outlive a flush. PRIME also shares this hardware
                // preference but depends on the new stream's display plane eligibility.
                if !decoder.refused() && decoder.hardware != Hardware::V4l2m2m {
                    let key = super::decoder_cache::MediaKey {
                        codec: codec_of(&setup),
                        requested: self.hardware,
                        opened: decoder.hardware,
                        format: setup.format,
                        width: setup.width,
                        height: setup.height,
                        chroma_packing: setup.chroma_packing,
                        pictures: self.pictures(&setup),
                        threads: self.software_threads,
                    };
                    eprintln!(
                        "nightjar: keeping the {} decoder for the stream that follows",
                        decoder.name
                    );
                    super::decoder_cache::park_media(key, decoder, self.generation);
                }
            }
            if !self.pyrowave_failed
                && let Some(decoder) = self
                    .pyrowave
                    .take()
                    .filter(super::pyrowave::Pyrowave::reusable)
            {
                let key = super::decoder_cache::PyroWaveKey {
                    width: setup.width as usize,
                    height: setup.height as usize,
                    chroma444: setup.format & VIDEO_FORMAT_MASK_YUV444 != 0,
                    ten_bit: setup.format & VIDEO_FORMAT_MASK_10BIT != 0,
                    gpu: self.gpu.is_some(),
                    device: self.gpu.map_or(0, |device| device.0 as usize),
                    slots: {
                        #[cfg(windows)]
                        {
                            super::direct_planes::plane_sets(self.shared.queue_limit)
                        }
                        #[cfg(not(windows))]
                        {
                            self.shared.queue_limit + 2
                        }
                    },
                };
                let name = lock(&self.shared.decoder).name.clone();
                eprintln!("nightjar: keeping the PyroWave decoder for the stream that follows");
                super::decoder_cache::park_pyrowave(key, decoder, name, self.generation);
            }
        }
        // Each decoder's own release waits for its driver, some without a limit (FFmpeg's Vulkan
        // decoder does): the log names the one that hangs (nightjar#414).
        let watch = nightjar_core::hang::HangWatch::start(
            self.decoder.as_ref().map_or_else(
                || "closing the FFmpeg decoder".to_owned(),
                |decoder| format!("closing FFmpeg's {} decoder", decoder.name),
            ),
            |line| eprintln!("nightjar: {line}"),
        );
        self.decoder = None;
        watch.next("closing Nightjar's own video decoder");
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            self.vt_direct = None;
            self.vt_direct_refused = false;
            self.vt_packed444_noted = false;
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        {
            self.vk_direct = None;
            self.vk_refused = false;
        }
        #[cfg(windows)]
        {
            self.d3d12_direct = None;
            self.d3d12_refused = false;
        }
        #[cfg(target_os = "linux")]
        {
            self.v4l2_direct = None;
            self.v4l2_refused = false;
        }
        #[cfg(target_os = "linux")]
        {
            self.vaapi_direct = None;
            self.vaapi_refused = false;
        }
        watch.next("closing the PyroWave decoder");
        self.pyrowave = None;
        watch.next("letting go of the last decoded pictures");
        // Clear queues only after every decoder/callback session is stopped and dropped so late
        // async callbacks cannot push stale frames into freshly cleared queues.
        lock(&self.shared.frames).clear();
        lock(&self.shared.pacer_backlog).clear();
        self.in_flight.clear();
        // Sticky per-stream setup state must not survive into a reuse of this
        // Decoder: production opens a fresh one per session, so this changes
        // nothing there, but a reused decoder would otherwise start with the
        // last stream's refusals and failure ladder still in force.
        self.refused.clear();
        self.prime_refused = false;
        self.stands_in = None;
        self.d3d11_rebuilt = false;
        self.pyrowave_failed = false;
        self.failing = Failing::default();
        self.reused = false;
        self.lost = false;
        self.skip_after_frame = false;
        self.pictured = false;
        if !keep {
            crate::media::wavelet_pool::clear();
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, target_os = "linux"))]
mod vaapi_submit_tests;

#[cfg(test)]
mod cleanup_tests {
    use super::*;

    #[test]
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    fn automatic_only_uses_checked_linux_nv12() {
        use NativeDecoding::{Automatic, Off, On};
        use nightjar_core::sdp::{VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265};
        for format in [VIDEO_FORMAT_H264, VIDEO_FORMAT_H265, VIDEO_FORMAT_AV1_MAIN8] {
            let expected = if cfg!(target_os = "linux") {
                Automatic
            } else {
                Off
            };
            assert_eq!(native_for_format(Automatic, format, false), expected);
            assert_eq!(native_for_format(On, format, false), On);
            assert_eq!(native_for_format(Off, format, false), Off);
            for (flags, packed) in [
                (VIDEO_FORMAT_MASK_10BIT, false),
                (VIDEO_FORMAT_MASK_YUV444, false),
                (0, true),
            ] {
                assert_eq!(native_for_format(Automatic, format | flags, packed), Off);
                assert_eq!(native_for_format(On, format | flags, packed), On);
            }
        }
    }

    #[test]
    fn native_decoding_require_the_builder_and_it_sets_the_choice() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let decoder = Decoder::new(shared.clone(), Hardware::None);
        assert_eq!(
            decoder.native_decoding,
            NativeDecoding::Off,
            "native decoders require the builder"
        );
        let decoder = Decoder::new(shared, Hardware::None).with_native_decoding(NativeDecoding::On);
        assert_eq!(
            decoder.native_decoding,
            NativeDecoding::On,
            "the builder stores the setting for the rungs' resolver"
        );
    }

    #[test]
    fn rebuild_decision_only_for_a_parameter_change_on_a_keyframe() {
        // Exhaustive over the shared decision: only (ParameterChange, keyframe)
        // rebuilds; a parameter change on a non-keyframe keeps the sticky
        // fallback, and no other failure class ever rebuilds — a generic
        // BadParams on a keyframe is still just a bad picture for a fresh
        // session to refuse again.
        assert!(rebuild_decision(RebuildKind::ParameterChange, true));
        assert!(!rebuild_decision(RebuildKind::ParameterChange, false));
        assert!(!rebuild_decision(RebuildKind::Other, true));
        assert!(!rebuild_decision(RebuildKind::Other, false));
    }

    #[test]
    fn decoder_cleanup_drains_frames_and_pacer_backlog() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let detached = shared.clone();
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = VideoSetup {
            format: nightjar_core::sdp::VIDEO_FORMAT_H264,
            width: 96,
            height: 64,
            fps: 60,
            chroma_packing: 0,
            logical_width: 96,
            logical_height: 64,
            color_space: 1,
            color_range: 0,
        };
        decoder.setup(&setup).unwrap();

        lock(&shared.frames).push_back(super::super::present::tests::decoded(1));
        lock(&shared.pacer_backlog).push_back(super::super::present::Pending {
            decoded: super::super::present::tests::decoded(2),
            present_us: 2,
            hold_us: 0,
            late: false,
            uploaded: false,
            phase_sampled: false,
            host_timed: false,
        });

        decoder.cleanup();
        drop(decoder);
        drop(shared);

        assert!(
            lock(&detached.frames).is_empty(),
            "frames drained on cleanup"
        );
        assert!(
            lock(&detached.pacer_backlog).is_empty(),
            "pacer_backlog drained on cleanup"
        );
    }

    #[test]
    fn cleanup_resets_sticky_setup_flags() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared, Hardware::None);
        decoder.refused.push((Hardware::None, 123));
        decoder.stands_in = Some(123);
        decoder.d3d11_rebuilt = true;
        decoder.pyrowave_failed = true;
        decoder.failing.given_up = true;
        decoder.reused = true;
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            decoder.vt_direct_refused = true;
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        {
            decoder.vk_refused = true;
        }
        #[cfg(windows)]
        {
            decoder.d3d12_refused = true;
        }
        #[cfg(target_os = "linux")]
        {
            decoder.v4l2_refused = true;
        }
        #[cfg(target_os = "linux")]
        {
            decoder.vaapi_refused = true;
            decoder.clock_hold = Some(std::fs::File::open("/dev/null").unwrap());
        }

        decoder.cleanup();
        #[cfg(target_os = "linux")]
        assert!(decoder.clock_hold.is_none());

        assert!(
            decoder.refused.is_empty(),
            "backend refusals are per-stream"
        );
        assert!(decoder.stands_in.is_none());
        assert!(!decoder.d3d11_rebuilt);
        assert!(!decoder.pyrowave_failed);
        assert!(!decoder.reused);
        assert_eq!(decoder.failing, Failing::default());
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        assert!(!decoder.vt_direct_refused);
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        assert!(!decoder.vk_refused);
        #[cfg(windows)]
        assert!(!decoder.d3d12_refused);
        #[cfg(target_os = "linux")]
        assert!(!decoder.v4l2_refused);
    }
}

#[cfg(test)]
mod rung_frame_failed_tests {
    use super::*;

    fn rung_setup() -> VideoSetup {
        VideoSetup {
            format: nightjar_core::sdp::VIDEO_FORMAT_H264,
            width: 128,
            height: 128,
            fps: 60,
            chroma_packing: 0,
            logical_width: 128,
            logical_height: 128,
            color_space: 1,
            color_range: 0,
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    fn no_failure_notice(shared: &Shared) {
        assert!(
            lock(&shared.notices)
                .iter()
                .all(|notice| !matches!(notice, Notice::DecoderFailed(_))),
            "the stream must not be ended for a native rung's pictureless run"
        );
    }

    /// Drives one pictured-less run through `frame_failed` the way a delayed first IDR
    /// does: reopen and rebuild stages keep the rung, and only GiveUp falls back.
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    fn assert_run_keeps_rung_then_falls_back(
        decoder: &mut Decoder,
        shared: &Shared,
        still_active: impl Fn(&Decoder) -> bool,
        after_fallback: impl Fn(&Decoder) -> bool,
    ) {
        for at in [0, 500_000, 1_000_000] {
            decoder.frame_failed(at);
        }
        assert!(still_active(decoder), "reopen stage keeps the rung");
        assert!(decoder.failing.reopened && !decoder.failing.given_up);
        no_failure_notice(shared);
        for at in [1_100_000, 1_600_000, 2_100_000] {
            decoder.frame_failed(at);
        }
        assert!(still_active(decoder), "rebuild stage keeps the rung");
        assert!(decoder.failing.rebuilt && !decoder.failing.given_up);
        no_failure_notice(shared);
        for at in [2_200_000, 2_700_000, 3_200_000] {
            decoder.frame_failed(at);
        }
        assert!(after_fallback(decoder), "GiveUp falls back stickily");
        assert!(decoder.decoder.is_some(), "FFmpeg took over");
        no_failure_notice(shared);
    }

    #[test]
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    fn vk_direct_give_up_falls_back_instead_of_ending_the_stream() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        decoder.decoder = None;
        decoder.vk_direct = Some(vk_direct::VkDirect::new(
            setup,
            shared.clone(),
            std::ptr::null_mut(),
            3,
        ));
        assert_run_keeps_rung_then_falls_back(
            &mut decoder,
            &shared,
            |decoder| decoder.vk_direct.is_some(),
            |decoder| decoder.vk_direct.is_none() && decoder.vk_refused,
        );
    }

    #[test]
    fn vt_direct_gate_admits_native_444_unpacked_and_refuses_packed() {
        use super::super::macos_vt::{VtCodec, direct_eligible, vt_rung_admits};
        use nightjar_core::sdp::*;
        // The pipeline gate is `vt_rung_admits` (renderer kind) plus
        // `direct_eligible` (codec and packing): native unpacked 4:4:4 enters in
        // every codec and depth on either presenter renderer, packed 4:4:4 and
        // PyroWave never do, and 4:2:0 never enters on the GPU renderer alone.
        // The full matrices are in `macos_vt_tests`.
        assert!(vt_rung_admits(false, true, VIDEO_FORMAT_H265_REXT10_444));
        assert!(!vt_rung_admits(false, true, VIDEO_FORMAT_H265_MAIN10));
        assert_eq!(
            direct_eligible(VIDEO_FORMAT_H264_HIGH8_444, 0, false, true),
            Some(VtCodec::H264)
        );
        assert_eq!(
            direct_eligible(VIDEO_FORMAT_H265_REXT10_444, 0, false, true),
            Some(VtCodec::Hevc)
        );
        assert_eq!(
            direct_eligible(VIDEO_FORMAT_AV1_HIGH8_444, 0, false, true),
            Some(VtCodec::Av1)
        );
        assert_eq!(
            direct_eligible(VIDEO_FORMAT_H265_REXT8_444, 1, false, true),
            None,
            "packed 4:4:4 is not a plain VideoToolbox surface"
        );
        assert_eq!(
            direct_eligible(VIDEO_FORMAT_PYROWAVE_MAIN10_444, 0, false, true),
            None
        );
    }

    #[test]
    #[cfg(windows)]
    fn an_active_d3d12_rung_recovers_with_rfi() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        decoder.d3d12_direct = Some(d3d12_direct::D3d12Direct::new(
            rung_setup(),
            shared.clone(),
            std::ptr::null_mut(),
        ));
        assert!(decoder.recovers_with_rfi());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn native_rungs_recover_with_rfi_unless_the_driver_hides_a_missing_reference() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let setup = rung_setup();
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let vaapi = vaapi_direct::VaapiDirect::new(setup, shared.clone(), None, 3);
        decoder.vaapi_direct = Some(vaapi);
        assert!(decoder.recovers_with_rfi());
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let vulkan = vk_direct::VkDirect::new(setup, shared.clone(), std::ptr::null_mut(), 3);
        decoder.vk_direct = Some(vulkan);
        assert!(decoder.recovers_with_rfi());
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        decoder.v4l2_direct = Some(v4l2_direct::V4l2Direct::new(setup, shared, String::new()));
        assert!(!decoder.recovers_with_rfi());
    }

    #[test]
    #[cfg(windows)]
    fn d3d12_direct_give_up_falls_back_instead_of_ending_the_stream() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        decoder.decoder = None;
        decoder.d3d12_direct = Some(d3d12_direct::D3d12Direct::new(
            setup,
            shared.clone(),
            std::ptr::null_mut(),
        ));
        assert_run_keeps_rung_then_falls_back(
            &mut decoder,
            &shared,
            |decoder| decoder.d3d12_direct.is_some(),
            |decoder| decoder.d3d12_direct.is_none() && decoder.d3d12_refused,
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn vaapi_submit_waits_for_an_idr_and_falls_back_on_a_bad_keyframe() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        decoder.decoder = None;
        decoder.vaapi_direct = Some(vaapi_direct::VaapiDirect::new(
            setup,
            shared.clone(),
            None,
            3,
        ));

        // No parameter sets yet. This must reach the native parser, even on a host without a GPU.
        let mut frame = Frame::default();
        assert_eq!(decoder.submit(&frame), DecodeStatus::NeedIdr);
        assert!(decoder.vaapi_direct.is_some());
        frame.frame_type = nightjar_core::video::FrameType::Idr;
        assert_eq!(decoder.submit(&frame), DecodeStatus::NeedIdr);
        assert!(decoder.vaapi_direct.is_none() && decoder.vaapi_refused);
        assert!(decoder.decoder.is_some() && !decoder.failing.given_up);
        assert_eq!(shared.counters.decode_errors.load(Ordering::Relaxed), 1);
        no_failure_notice(&shared);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn vaapi_submit_presenter_refusal_reopens_ffmpeg_before_feeding_the_frame() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        decoder.decoder = None;
        decoder.vaapi_direct = Some(vaapi_direct::VaapiDirect::new(
            setup,
            shared.clone(),
            None,
            3,
        ));
        shared
            .present_refused
            .store(decoder.installed_us.max(1), Ordering::Relaxed);

        assert_eq!(decoder.submit(&Frame::default()), DecodeStatus::NeedIdr);
        assert!(decoder.vaapi_direct.is_none() && decoder.vaapi_refused);
        assert!(decoder.decoder.is_some() && !decoder.failing.given_up);
        assert_eq!(shared.present_refused.load(Ordering::Relaxed), 0);
        assert_eq!(shared.counters.decode_errors.load(Ordering::Relaxed), 0);
        no_failure_notice(&shared);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_stream_names_the_vaapi_decoder_that_was_left_out_once() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let hevc = nightjar_core::sdp::VIDEO_FORMAT_H265;
        // A node no device has: the answer stays for the whole test process.
        let pictures = media::Pictures {
            vaapi_node: media::VaapiNode::Display(9_997),
            ..media::Pictures::default()
        };
        let mut said = |now| {
            decoder.say_vaapi_left_out(media::Codec::Hevc, pictures, hevc, now);
            std::mem::take(&mut *lock(&shared.notices))
        };
        assert!(said(Hardware::V4l2m2m).is_empty(), "nothing was wrong yet");
        media::picture_check::leave_out(media::Codec::Hevc, pictures);
        assert!(said(Hardware::None).is_empty(), "software says so itself");
        let notices = said(Hardware::V4l2m2m);
        assert!(matches!(notices.as_slice(), [Notice::DecoderChanged(text)]
                if text.contains(Hardware::Vaapi.label()) && text.contains(Hardware::V4l2m2m.label())));
        assert!(said(Hardware::V4l2m2m).is_empty(), "said once a stream");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn vaapi_direct_give_up_falls_back_instead_of_ending_the_stream() {
        // Linux mirror of the v4l2 test below: the vaapi arm of `frame_failed`
        // is `#[cfg(target_os = "linux")]`, so this only compiles/runs in the
        // Linux suite.
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        decoder.decoder = None;
        decoder.vaapi_direct = Some(vaapi_direct::VaapiDirect::new(
            setup,
            shared.clone(),
            None,
            3,
        ));
        assert_run_keeps_rung_then_falls_back(
            &mut decoder,
            &shared,
            |decoder| decoder.vaapi_direct.is_some(),
            |decoder| decoder.vaapi_direct.is_none() && decoder.vaapi_refused,
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn v4l2_direct_give_up_falls_back_instead_of_ending_the_stream() {
        // Linux mirror of the vk/d3d12 tests above: the v4l2 arm of
        // `frame_failed` is `#[cfg(target_os = "linux")]`, so this only
        // compiles/runs in the Linux suite.
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        decoder.decoder = None;
        decoder.v4l2_direct = Some(v4l2_direct::V4l2Direct::new(
            setup,
            shared.clone(),
            String::new(),
        ));
        assert_run_keeps_rung_then_falls_back(
            &mut decoder,
            &shared,
            |decoder| decoder.v4l2_direct.is_some(),
            |decoder| decoder.v4l2_direct.is_none() && decoder.v4l2_refused,
        );
    }

    #[test]
    fn cleanup_stops_decoders_before_clearing_queues() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut decoder = Decoder::new(shared.clone(), Hardware::None);
        let setup = rung_setup();
        decoder.setup(&setup).unwrap();
        let before = decoder_generation();
        lock(&shared.frames).push_back(Decoded {
            picture: crate::media::Picture::Taken,
            setup,
            rtp: 1,
            number: 1,
            receive_us: 0,
            enqueue_us: 0,
            input_us: 0,
            ready_us: 0,
            host_latency: 0,
            capture_start_host_us: 0,
            early: 0,
            first_block_us: 0,
            visible: None,
        });
        decoder.cleanup();
        assert!(decoder.decoder.is_none());
        assert!(lock(&shared.frames).is_empty());
        assert!(lock(&shared.pacer_backlog).is_empty());
        assert!(decoder.in_flight.is_empty());
        let _ = before;
    }
}
