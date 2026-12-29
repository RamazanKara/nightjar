//! Decoded FFmpeg `Frame`, `Picture` presentation wrapper, pixel-format classification, and
//! Windows D3D11VA / HDR10+ / Dolby Vision frame metadata accessors.

#[cfg(windows)]
use std::ffi::c_void;
use std::ffi::{CStr, c_int};
use std::ptr::NonNull;

#[cfg(windows)]
use super::d3d11;
use super::ffi::*;
use super::{
    FRAME_D3D11, FRAME_D3D11_444, FRAME_NV12, FRAME_P010, FRAME_VIDEOTOOLBOX, FRAME_WAVELET,
    FRAME_YUV420P, FRAME_YUV420P10, FRAME_YUV444P, FRAME_YUV444P10, FRAME_YUV444P16, FrameInfo,
    centred_chroma, wavelet_pool,
};
// Linux and macOS (unix): DMA-BUF and Vulkan picture kind constants.
#[cfg(unix)]
use super::{FRAME_DMABUF, FRAME_VULKAN, FRAME_VULKAN_INTERLEAVED444, FRAME_VULKAN444};

/// The presenter's kind (`FRAME_*`) and 10-bit flag of a picture of `format`, whose hardware
/// frames context holds `sw_format` pictures (None without one); `dmabuf`: a VAAPI picture
/// exported as DMA-BUFs. Kind 4 is a picture nothing here shows.
pub(super) fn frame_kind(
    format: AVPixelFormat,
    sw_format: Option<AVPixelFormat>,
    dmabuf: bool,
) -> (c_int, c_int) {
    match format {
        #[cfg(target_os = "linux")]
        AV_PIX_FMT_DRM_PRIME if dmabuf => (FRAME_DMABUF, 0),
        AV_PIX_FMT_NV12 => (FRAME_NV12, 0),
        AV_PIX_FMT_P010LE => (FRAME_P010, 1),
        AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P => (FRAME_YUV420P, 0),
        AV_PIX_FMT_YUV444P | AV_PIX_FMT_YUVJ444P => (FRAME_YUV444P, 0),
        AV_PIX_FMT_YUV420P10LE => (FRAME_YUV420P10, 1),
        AV_PIX_FMT_YUV444P10LE => (FRAME_YUV444P10, 1),
        // NVDEC's 10-bit 4:4:4 copied to memory: its samples are in the high bits.
        AV_PIX_FMT_YUV444P16LE => (FRAME_YUV444P16, 1),
        // VideoToolbox: only NV12 and P010 surfaces copy into the presenter's textures; a 4:4:4
        // surface is a picture nothing here can show.
        AV_PIX_FMT_VIDEOTOOLBOX => match sw_format {
            Some(AV_PIX_FMT_NV12) => (FRAME_VIDEOTOOLBOX, 0),
            Some(AV_PIX_FMT_P010LE) => (FRAME_VIDEOTOOLBOX, 1),
            _ => (4, 0),
        },
        // NV12 and P010 surfaces copy into the presenter's textures. FFmpeg names the 4:4:4 ones
        // by their packing: AYUV is VUYX, Y410 XV30 and Y416 XV36 (XV48 for 16-bit samples).
        // Without a frames context, NV12.
        AV_PIX_FMT_D3D11 => match sw_format.unwrap_or(AV_PIX_FMT_NV12) {
            AV_PIX_FMT_NV12 => (FRAME_D3D11, 0),
            AV_PIX_FMT_P010LE => (FRAME_D3D11, 1),
            AV_PIX_FMT_VUYX | AV_PIX_FMT_VUYA => (FRAME_D3D11_444, 0),
            AV_PIX_FMT_XV30LE | AV_PIX_FMT_XV36LE => (FRAME_D3D11_444, 1),
            // Only FFmpeg builds as new as Windows' name XV48; D3D11 is Windows' alone.
            #[cfg(windows)]
            AV_PIX_FMT_XV48LE => (FRAME_D3D11_444, 1),
            _ => (4, 0),
        },
        // Linux and macOS (unix): Vulkan video and mapped VAAPI frame kinds.
        #[cfg(unix)]
        AV_PIX_FMT_VULKAN => match sw_format.unwrap_or(AV_PIX_FMT_NONE) {
            AV_PIX_FMT_NV12 => (FRAME_VULKAN, 0),
            AV_PIX_FMT_P010LE => (FRAME_VULKAN, 1),
            AV_PIX_FMT_NV24 => (FRAME_VULKAN444, 0),
            AV_PIX_FMT_P410LE => (FRAME_VULKAN444, 1),
            // A mapped 4:4:4 VAAPI picture (`vulkan_video::interleaved_444`).
            AV_PIX_FMT_RGBA => (FRAME_VULKAN_INTERLEAVED444, 0),
            AV_PIX_FMT_XV30LE => (FRAME_VULKAN_INTERLEAVED444, 1),
            // Not two planes the presenter copies (`vulkan_video::Planes`).
            _ => (4, 0),
        },
        // Linux and macOS (unix): VAAPI surface exported as DMA-BUFs.
        #[cfg(unix)]
        AV_PIX_FMT_VAAPI if dmabuf => (
            FRAME_DMABUF,
            i32::from(sw_format == Some(AV_PIX_FMT_P010LE)),
        ),
        _ => {
            let _ = dmabuf;
            (4, 0)
        }
    }
}

/// Software H.264 and HEVC copy the picture before the next decoder call.
/// Keep a bounded set of pixel buffers. Each private header becomes writable
/// again once the presenter releases all references to the same planes.
pub(super) struct PlanarFrames {
    frames: std::sync::Arc<FramePool>,
    pixels: Vec<Frame>,
    limit: usize,
    shape: (c_int, c_int, c_int),
}

impl PlanarFrames {
    pub(super) fn new(frames: std::sync::Arc<FramePool>) -> Self {
        Self {
            frames,
            pixels: Vec::new(),
            limit: 0,
            shape: (0, 0, 0),
        }
    }

    pub(super) fn clear(&mut self) {
        self.pixels.clear();
    }

    /// Cap the private cache at both the header pool depth and 128 MiB of
    /// backing buffers. A large picture still decodes when it exceeds this
    /// budget, and presenter references keep their own lifetimes.
    fn limit_for(bytes: usize) -> usize {
        (128usize * 1024 * 1024)
            .checked_div(bytes)
            .unwrap_or(0)
            .min(POOLED_FRAMES)
    }

    /// The caller fills every visible row and supplies the current metadata.
    /// A failed copy releases its storage without publishing a partial picture.
    pub(super) fn picture(
        &mut self,
        width: c_int,
        height: c_int,
        format: c_int,
        fill: impl FnOnce(&mut AVFrame) -> Option<()>,
    ) -> Option<Frame> {
        if width <= 0
            || height <= 0
            || !matches!(
                format,
                AV_PIX_FMT_YUV420P
                    | AV_PIX_FMT_YUV420P10LE
                    | AV_PIX_FMT_YUV444P
                    | AV_PIX_FMT_YUV444P10LE
            )
        {
            return None;
        }
        let shape = (width, height, format);
        if shape != self.shape {
            self.pixels.clear();
            self.shape = shape;
        }
        let free = self.pixels.iter().rposition(|picture| {
            // SAFETY: the decoder alone owns this header. Other threads can
            // release their references but cannot acquire one from this cache.
            picture
                .raw_ptr()
                .is_some_and(|p| unsafe { av_frame_is_writable(p) != 0 })
        });
        let frame = if let Some(i) = free {
            self.pixels.swap_remove(i)
        } else {
            let frame = Frame::pooled(&self.frames)?;
            // SAFETY: a pooled header is empty and exclusively owned.
            unsafe {
                let raw = &mut *frame.raw_ptr()?;
                (raw.width, raw.height, raw.format) = shape;
                if av_frame_get_buffer(raw, 32) < 0 {
                    return None;
                }
                // FFmpeg allocates the same layout for this shape and alignment.
                // These video formats have at most three planes, all backed
                // by live buffer references in buf, including stride padding.
                if self.pixels.is_empty() {
                    let bytes = raw
                        .buf
                        .iter()
                        .take_while(|p| !p.is_null())
                        .fold(0usize, |total, &p| total.saturating_add((*p).size));
                    self.limit = Self::limit_for(bytes);
                }
            }
            frame
        };
        // SAFETY: both paths give us exclusive access until the copy completes.
        fill(unsafe { &mut *frame.raw_ptr()? })?;
        if self.pixels.len() < self.limit
            && let Some(spare) = frame.reference()
        {
            self.pixels.push(spare);
        }
        Some(frame)
    }
}

#[test]
fn planar_cache_budget_counts_padded_storage_and_permits_uncached_pictures() {
    assert_eq!(PlanarFrames::limit_for(1), POOLED_FRAMES);
    assert_eq!(PlanarFrames::limit_for(3840 * 2160 * 6), 2);
    assert_eq!(PlanarFrames::limit_for(64 * 1024 * 1024 + 1), 1);
    assert_eq!(PlanarFrames::limit_for(7680 * 4320 * 6), 0);
    assert_eq!(PlanarFrames::limit_for(usize::MAX), 0);
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[derive(Clone, Copy)]
pub(crate) enum Readback {
    Decoder,
    #[cfg(target_os = "linux")]
    Presenter,
    #[cfg(target_os = "linux")]
    Hlg,
    Work,
}

/// The empty `AVFrame` structures a decoder and its presenter pass back and forth: the decoder
/// makes its pictures from them, and the presenter gives each back when it lets the picture go
/// instead of freeing it. Bounded, so a presenter that stops taking pictures cannot keep more
/// than a few.
pub(super) struct FramePool {
    // Shared by the decoder and presenter. Only successful CPU fallbacks touch these.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    readbacks: [std::sync::atomic::AtomicU64; Readback::Work as usize + 1],
    free: std::sync::Mutex<Vec<NonNull<AVFrame>>>,
    /// The structures made and the ones taken back, for the tests that count allocations.
    #[cfg(test)]
    made: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    reused: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    given: std::sync::atomic::AtomicU64,
}

/// The empty frame structures a decoder keeps for its stream's pictures: the one being decoded,
/// the presenter's queue (8 pictures at most, host times keeps every one) and the pacer's share,
/// with room for a stray one. Each structure is a few hundred bytes. `PlanarFrames`
/// separately caps the pixels it retains at this count and a byte budget.
pub(super) const POOLED_FRAMES: usize = 16;

// SAFETY: An `AVFrame` structure is allocated and freed by whichever thread FFmpeg's frame API is
// called on; a pooled one is unreferenced and empty, and only its former owner takes it again.
unsafe impl Send for FramePool {}
unsafe impl Sync for FramePool {}

impl FramePool {
    pub(super) fn new() -> Self {
        Self {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            readbacks: Default::default(),
            free: std::sync::Mutex::default(),
            #[cfg(test)]
            made: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            reused: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            given: std::sync::atomic::AtomicU64::new(0),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(super) fn finish_readbacks(&self) -> u64 {
        let total = self.readbacks
            .iter()
            .map(|count| count.swap(0, std::sync::atomic::Ordering::Relaxed))
            .sum::<u64>();
        if total != 0 {
            eprintln!("nightjar: hardware video CPU readbacks for texture upload: {total}");
        }
        total
    }

    /// An empty frame: one a picture gave back, or a new one.
    pub(super) fn take(&self) -> Option<NonNull<AVFrame>> {
        if let Some(raw) = self.free.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            #[cfg(test)]
            self.reused
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Some(raw);
        }
        #[cfg(test)]
        self.made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: An allocated structure, empty as FFmpeg makes it.
        NonNull::new(unsafe { av_frame_alloc() })
    }

    /// Takes an empty frame back for the next picture, or frees it when the pool is full.
    pub(super) fn give(&self, raw: NonNull<AVFrame>) {
        #[cfg(test)]
        self.given
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: The picture is being let go; what it held (a decoder surface, a mapping) is
        // unreferenced here, as `av_frame_free` did, before the structure is reused.
        unsafe { av_frame_unref(raw.as_ptr()) };
        let kept = {
            let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
            if free.len() < POOLED_FRAMES {
                free.push(raw);
                true
            } else {
                false
            }
        };
        if !kept {
            // SAFETY: An empty structure of `av_frame_alloc`, no longer pooled.
            unsafe { av_frame_free(&mut raw.as_ptr()) };
        }
    }

    #[cfg(test)]
    pub(super) fn counts(&self) -> (u64, u64) {
        (
            self.made.load(std::sync::atomic::Ordering::Relaxed),
            self.reused.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// How many structures pictures gave back, for the tests that pin bridged frames never
    /// touching the pool when they are referenced or dropped. Those tests are the
    /// Windows-only d3d11 module's, so the counter exists only for them.
    #[cfg(all(test, windows))]
    pub(super) fn given_count(&self) -> u64 {
        self.given.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn idle(&self) -> usize {
        self.free.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl Drop for FramePool {
    fn drop(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        self.finish_readbacks();
        // SAFETY: Empty structures of `av_frame_alloc`, and no picture holds them: it holds the
        // pool instead.
        for raw in self
            .free
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            unsafe { av_frame_free(&mut raw.as_ptr()) };
        }
    }
}

pub struct Frame {
    /// Backing FFmpeg frame (`None` for native/bridged frames decoupled from `AVFrame`).
    pub(crate) raw: Option<NonNull<AVFrame>>,
    pub(super) wavelet: bool,
    /// The decoder's empty frames: a picture made from one goes back there when it is let go, so
    /// the stream allocates no frame struct per picture. None for a frame made elsewhere (the
    /// wavelet pass or a bridged/native frame).
    pool: Option<std::sync::Arc<FramePool>>,
    /// The VAAPI surface's DMA-BUFs, for a presenter that imports them.
    // Linux and macOS (unix): DMA-BUF export attached to VAAPI frames.
    #[cfg(unix)]
    pub(super) dmabuf: Option<Box<crate::dmabuf::Export>>,
    /// Renderer-visible NT-handle shared texture exported from a separate D3D11 decode device.
    #[cfg(windows)]
    pub(super) shared: Option<d3d11::SharedFrame>,
    /// Picture metadata snapshotted before unreffing the decoder's `AVFrame` on bridge export.
    #[cfg(windows)]
    pub(super) exported: Option<ExportedMeta>,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub(super) struct ExportedMeta {
    pub(super) info: FrameInfo,
    pub(super) hdr10_plus: Option<f32>,
    pub(super) dolby_vision: Option<DolbyVision>,
    pub(super) format_name: &'static str,
    pub(super) corrupt: bool,
}

// An owned AVFrame reference can be handed from the decoder to the renderer.
unsafe impl Send for Frame {}

impl Frame {
    pub(super) fn new(raw: NonNull<AVFrame>) -> Self {
        Self {
            raw: Some(raw),
            wavelet: false,
            pool: None,
            // Linux and macOS (unix): no DMA-BUF export by default.
            #[cfg(unix)]
            dmabuf: None,
            #[cfg(windows)]
            shared: None,
            #[cfg(windows)]
            exported: None,
        }
    }

    /// An empty frame of `pool`, which takes its structure back when the picture is let go.
    pub(super) fn pooled(pool: &std::sync::Arc<FramePool>) -> Option<Self> {
        Some(Self {
            raw: Some(pool.take()?),
            wavelet: false,
            pool: Some(pool.clone()),
            // Linux and macOS (unix): no DMA-BUF export by default.
            #[cfg(unix)]
            dmabuf: None,
            #[cfg(windows)]
            shared: None,
            #[cfg(windows)]
            exported: None,
        })
    }

    /// Creates a bridged D3D11 frame decoupled from FFmpeg's `AVFrame` and `FramePool`.
    #[cfg(windows)]
    pub(super) fn from_shared(shared: d3d11::SharedFrame, exported: ExportedMeta) -> Self {
        Self {
            raw: None,
            wavelet: false,
            pool: None,
            shared: Some(shared),
            exported: Some(exported),
        }
    }

    /// Raw FFmpeg `AVFrame` pointer, or `None` for frames decoupled from FFmpeg.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn raw_ptr(&self) -> Option<*mut AVFrame> {
        self.raw.map(NonNull::as_ptr)
    }

    /// An empty frame of this picture's pool, or a new one when it has none.
    fn empty_like(&self) -> Option<Self> {
        match &self.pool {
            Some(pool) => Self::pooled(pool),
            None => Some(Self::new(NonNull::new(unsafe { av_frame_alloc() })?)),
        }
    }

    /// Another reference to the same picture (its surface, for a hardware one), without the
    /// export: what keeps an imported surface from going back to the decoder while it is shown.
    pub fn reference(&self) -> Option<Self> {
        #[cfg(windows)]
        if let Some(shared) = &self.shared {
            // Bridged frames already released FFmpeg's `AVFrame`; clone only the shared surface
            // lease and snapshotted metadata with zero `FramePool` locking or heap allocation.
            return Some(Self {
                raw: None,
                wavelet: self.wavelet,
                pool: None,
                shared: Some(shared.clone()),
                exported: self.exported,
            });
        }
        let src = self.raw?;
        let mut frame = self.empty_like()?;
        let dst = frame.raw?;
        // SAFETY: a live frame; the reference is a new one to its buffers, in a frame of the pool.
        if unsafe { av_frame_ref(dst.as_ptr(), src.as_ptr()) } < 0 {
            return None;
        }
        frame.wavelet = self.wavelet;
        Some(frame)
    }

    #[cfg(all(windows, test))]
    pub(super) fn from_test_shared(
        shared: d3d11::SharedFrame,
        width: i32,
        height: i32,
        ten_bit: bool,
    ) -> Option<Self> {
        Some(Self::from_shared(
            shared,
            ExportedMeta {
                info: FrameInfo {
                    width,
                    height,
                    kind: FRAME_D3D11,
                    ten_bit: i32::from(ten_bit),
                    pts: 0,
                    data: [std::ptr::null_mut(); 3],
                    linesize: [0; 3],
                    color_space: 1,
                    color_range: 1,
                    color_trc: 1,
                    centred_chroma: false,
                },
                hdr10_plus: None,
                dolby_vision: None,
                format_name: if ten_bit { "p010le" } else { "nv12" },
                corrupt: false,
            },
        ))
    }

    /// Notes that `Present` flushed the renderer queue, skipping a redundant `Drop` flush.
    pub fn mark_d3d11_flushed(&self) {
        #[cfg(windows)]
        if let Some(shared) = &self.shared {
            shared.mark_renderer_flushed();
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn mapped_readback(&self, path: Readback, memory: &Self, reason: &'static str) {
        if let Some(raw) = memory.raw {
            // SAFETY: the live mapped frame owns its AVFrame.
            self.readback(path, unsafe { raw.as_ref().format } as AVPixelFormat, reason);
        }
    }

    /// Count completed transfers, even when the presenter later drops the picture.
    /// Format lookup and logging happen once per path, never on a native GPU handoff.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) fn readback(&self, path: Readback, format: AVPixelFormat, reason: &'static str) {
        let Some(pool) = &self.pool else { return };
        if pool.readbacks[path as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            let info = self.info();
            let output = Self::pixel_format_name(format);
            eprintln!(
                "nightjar: {} {}x{} CPU readback to {output} for texture upload: {reason}",
                self.format_name(), info.width, info.height
            );
        }
    }

    /// A VAAPI picture mapped for reading, not transferred: the driver's copy of the surface goes
    /// to the presenter's texture upload as it is, where a transfer copies it once more into a new
    /// frame first. The mapping holds the surface until the picture is dropped, as a D3D11
    /// picture does.
    pub fn map_to_memory(&self) -> Option<Self> {
        let src = self.raw?;
        // SAFETY: a live frame; the mapping is a new frame of its own.
        unsafe {
            let memory = self.empty_like()?;
            let dst = memory.raw?;
            // SAND storage is tiled. Mapping it directly would expose stripes to SDL.
            #[cfg(target_os = "linux")]
            if src.as_ref().format == AV_PIX_FMT_DRM_PRIME {
                (*dst.as_ptr()).format = AV_PIX_FMT_NV12;
                return (av_hwframe_transfer_data(dst.as_ptr(), src.as_ptr(), 0) >= 0
                    && av_frame_copy_props(dst.as_ptr(), src.as_ptr()) >= 0)
                    .then_some(memory);
            }
            (av_hwframe_map(dst.as_ptr(), src.as_ptr(), AV_HWFRAME_MAP_READ as c_int) >= 0
                && av_frame_copy_props(dst.as_ptr(), src.as_ptr()) >= 0)
                .then_some(memory)
        }
    }

    /// Whether FFmpeg says the picture is damaged: flagged corrupt (missing references, concealed
    /// slices) or with decode error flags.
    pub fn corrupt(&self) -> bool {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.corrupt;
        }
        let Some(raw) = self.raw else {
            return false;
        };
        // SAFETY: a live frame.
        let frame = unsafe { raw.as_ref() };
        frame.flags & AV_FRAME_FLAG_CORRUPT as c_int != 0 || frame.decode_error_flags != 0
    }

    /// The exported DMA-BUFs of a `FRAME_DMABUF` picture.
    // Linux and macOS (unix): DMA-BUF export accessor.
    #[cfg(unix)]
    pub fn dmabuf(&self) -> Option<&crate::dmabuf::Export> {
        self.dmabuf.as_deref()
    }

    pub fn wavelet(width: usize, height: usize) -> Result<Self, String> {
        wavelet_pool::alloc(width, height)
    }

    pub fn info(&self) -> FrameInfo {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.info;
        }
        let Some(raw) = self.raw else {
            return FrameInfo {
                width: 0,
                height: 0,
                kind: 4,
                ten_bit: 0,
                pts: 0,
                data: [std::ptr::null_mut(); 3],
                linesize: [0; 3],
                color_space: 0,
                color_range: 0,
                color_trc: 0,
                centred_chroma: false,
            };
        };
        unsafe {
            let frame = raw.as_ref();
            let (kind, ten_bit) = if self.wavelet {
                (FRAME_WAVELET, 0)
            } else {
                let sw_format = (!frame.hw_frames_ctx.is_null()).then(|| {
                    (*((*frame.hw_frames_ctx).data.cast::<AVHWFramesContext>())).sw_format
                });
                // Linux and macOS (unix): check whether this frame carries a DMA-BUF export.
                #[cfg(unix)]
                let dmabuf = self.dmabuf.is_some();
                // Non-Unix platforms (Windows): frames never carry DMA-BUF exports.
                #[cfg(not(unix))]
                let dmabuf = false;
                frame_kind(frame.format as AVPixelFormat, sw_format, dmabuf)
            };
            FrameInfo {
                width: frame.width,
                height: frame.height,
                kind,
                ten_bit,
                pts: frame.pts,
                data: [frame.data[0], frame.data[1], frame.data[2]],
                linesize: [frame.linesize[0], frame.linesize[1], frame.linesize[2]],
                color_space: frame.colorspace as i32,
                color_range: frame.color_range as i32,
                color_trc: frame.color_trc as i32,
                centred_chroma: centred_chroma(frame.chroma_location),
            }
        }
    }

    pub fn format_name(&self) -> String {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.format_name.to_owned();
        }
        let Some(raw) = self.raw else {
            return "unknown".into();
        };
        // SAFETY: the live frame owns its AVFrame.
        Self::pixel_format_name(unsafe { raw.as_ref().format } as AVPixelFormat)
    }

    fn pixel_format_name(format: AVPixelFormat) -> String {
        // SAFETY: FFmpeg returns a static terminated name or null for an unknown format.
        unsafe {
            let name = av_get_pix_fmt_name(format);
            if name.is_null() {
                "unknown".into()
            } else {
                CStr::from_ptr(name).to_string_lossy().into_owned()
            }
        }
    }

    #[cfg(windows)]
    pub fn copy_to_d3d11(&self, texture: *mut c_void, width: i32, height: i32) -> bool {
        if let Some(shared) = &self.shared {
            // SAFETY: Caller guarantees `texture` is a live `ID3D11Texture2D` on the renderer device.
            return unsafe { shared.copy_to_renderer_texture(texture, width, height) };
        }
        let Some(raw) = self.raw else {
            return false;
        };
        // SAFETY: Caller guarantees `texture` is a live `ID3D11Texture2D`; `raw` is live.
        unsafe { d3d11::copy_shared_device_frame(raw.as_ref(), texture, width, height) }
    }
}

impl Frame {
    /// The frame's HDR10+ (SMPTE ST 2094-40) scene peak in nits: the largest MaxSCL of its first
    /// processing window, as libplacebo maps it (`10000 * maxscl`). None without HDR10+ or when
    /// the peak is 0.
    pub fn hdr10_plus_peak(&self) -> Option<f32> {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.hdr10_plus;
        }
        let raw = self.raw?;
        // SAFETY: Side data of the live AVFrame, sized as FFmpeg made it.
        unsafe {
            if raw.as_ref().nb_side_data == 0 {
                return None;
            }
            let side = av_frame_get_side_data(raw.as_ptr(), AV_FRAME_DATA_DYNAMIC_HDR_PLUS);
            if side.is_null() || (*side).size < std::mem::size_of::<AVDynamicHDRPlus>() {
                return None;
            }
            let metadata = &*(*side).data.cast::<AVDynamicHDRPlus>();
            if metadata.num_windows == 0 {
                return None;
            }
            let peak = metadata.params[0]
                .maxscl
                .iter()
                .filter(|r| r.den != 0)
                .map(|r| 10000.0 * f64::from(r.num) / f64::from(r.den))
                .fold(0.0, f64::max);
            (peak > 0.0).then_some(peak as f32)
        }
    }

    /// Whether the picture's 4:2:0 chroma sits midway between its luma columns, as the stream
    /// says (`AVFrame::chroma_location`), rather than on the left one.
    pub fn centred_chroma(&self) -> bool {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.info.centred_chroma;
        }
        let Some(raw) = self.raw else {
            return false;
        };
        // SAFETY: A plain field of the live AVFrame.
        centred_chroma(unsafe { raw.as_ref() }.chroma_location)
    }

    /// True when the decoded frame carries Dolby Vision RPU side data
    /// (`AV_FRAME_DATA_DOVI_METADATA`), available across all platforms so client-side 3D LUT
    /// gating never misclassifies Dolby Vision pictures as plain HDR10.
    pub fn has_dolby_vision(&self) -> bool {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.dolby_vision.is_some();
        }
        let Some(raw) = self.raw else {
            return false;
        };
        // SAFETY: Read-only inspection of the live AVFrame's side data array.
        unsafe {
            if raw.as_ref().nb_side_data == 0 {
                return false;
            }
            !av_frame_get_side_data(raw.as_ptr(), AV_FRAME_DATA_DOVI_METADATA).is_null()
        }
    }
}

/// A D3D11VA picture: the decoder's texture array and the picture's slice in it.
#[cfg(windows)]
pub struct D3d11Surface {
    pub texture: *mut c_void,
    pub slice: u32,
    /// The textures were made with `D3D11_BIND_SHADER_RESOURCE` (`bind_frames`).
    pub readable: bool,
}

#[cfg(windows)]
impl Frame {
    pub fn d3d11_surface(&self) -> Option<D3d11Surface> {
        // SAFETY: `self.raw`, when present, is a live `AVFrame`.
        unsafe { d3d11::surface_of(self.raw.map(|r| r.as_ref()), self.shared.as_ref()) }
    }

    pub fn wait_d3d11_ready(&self) -> Result<(), String> {
        self.shared
            .as_ref()
            .map_or(Ok(()), d3d11::SharedFrame::wait_on_renderer)
    }

    pub fn is_d3d11_bridge(&self) -> bool {
        self.shared.is_some()
    }

    pub fn d3d11_bridge_id(&self) -> Option<u64> {
        self.shared.as_ref().map(d3d11::SharedFrame::bridge_id)
    }

    pub fn with_decoder_lock(&self, f: &mut dyn FnMut()) {
        // SAFETY: `self.raw`, when present, is a live `AVFrame`.
        unsafe { d3d11::with_lock(self.raw.map(|r| r.as_ref()), self.shared.as_ref(), f) }
    }
    pub fn with_shared_device_lock(&self, f: &mut dyn FnMut()) {
        // SAFETY: `self.raw`, when present, is a live `AVFrame`.
        unsafe {
            d3d11::with_shared_device_lock(self.raw.map(|r| r.as_ref()), self.shared.as_ref(), f)
        }
    }

    /// What the frame's Dolby Vision RPU says, from the metadata FFmpeg's HEVC, AV1 and dav1d
    /// decoders attach to every frame with an RPU (`AV_FRAME_DATA_DOVI_METADATA`). None without one.
    pub fn dolby_vision(&self) -> Option<DolbyVision> {
        #[cfg(windows)]
        if let Some(meta) = &self.exported {
            return meta.dolby_vision;
        }
        let raw = self.raw?;
        // SAFETY: Side data of the live AVFrame, sized as FFmpeg made it; the offsets are FFmpeg's
        // and checked against that size.
        unsafe {
            if raw.as_ref().nb_side_data == 0 {
                return None;
            }
            let side = av_frame_get_side_data(raw.as_ptr(), AV_FRAME_DATA_DOVI_METADATA);
            if side.is_null() || (*side).size < std::mem::size_of::<AVDOVIMetadata>() {
                return None;
            }
            let metadata = &*(*side).data.cast::<AVDOVIMetadata>();
            let within = |offset: usize, size: usize| {
                offset
                    .checked_add(size)
                    .is_some_and(|end| end <= (*side).size)
            };
            if !within(
                metadata.header_offset,
                std::mem::size_of::<AVDOVIRpuDataHeader>(),
            ) || !within(
                metadata.color_offset,
                std::mem::size_of::<AVDOVIColorMetadata>(),
            ) {
                return None;
            }
            let header = &*(*side)
                .data
                .add(metadata.header_offset)
                .cast::<AVDOVIRpuDataHeader>();
            let color = &*(*side)
                .data
                .add(metadata.color_offset)
                .cast::<AVDOVIColorMetadata>();
            let level1 = av_dovi_find_level(metadata, 1);
            let max_pq = if level1.is_null() {
                None
            } else {
                Some((*level1).__bindgen_anon_1.l1.max_pq)
            };
            Some(DolbyVision::of(
                header.vdr_rpu_profile,
                header.bl_video_full_range_flag,
                max_pq,
                color.source_max_pq,
            ))
        }
    }
}

/// The parts of a Dolby Vision RPU the tone map takes.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DolbyVision {
    /// The frame's peak in nits: L1's maximum PQ, else the source display's maximum.
    pub peak: Option<f32>,
    /// Profile 5: IPT pictures without an HDR10 base layer (FFmpeg's `ff_dovi_guess_profile_hevc`:
    /// RPU profile 0 with a full-range base layer).
    pub ipt: bool,
}

#[cfg(windows)]
impl DolbyVision {
    /// From the RPU's profile and base-layer range, and its L1 and source maximum in 12-bit PQ.
    pub fn of(
        vdr_rpu_profile: u8,
        full_range_base: u8,
        l1_max_pq: Option<u16>,
        source_max_pq: u16,
    ) -> Self {
        let nits = |pq: u16| {
            (pq > 0)
                .then(|| crate::stream::direct::pq_nits(f64::from(pq.min(4095)) / 4095.0) as f32)
        };
        Self {
            peak: l1_max_pq.and_then(nits).or_else(|| nits(source_max_pq)),
            ipt: vdr_rpu_profile == 0 && full_range_base != 0,
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // Linux and macOS (unix): close DMA-BUF FDs before returning the VAAPI surface to FFmpeg's pool.
        #[cfg(unix)]
        {
            self.dmabuf = None;
        }
        if let Some(raw) = self.raw {
            match &self.pool {
                // The presenter gave the picture back: its structure becomes the decoder's next one.
                Some(pool) => pool.give(raw),
                None => unsafe { av_frame_free(&mut raw.as_ptr()) },
            }
        }
    }
}

/// Picture metadata for a native Vulkan Video picture: sizes and colour facts the presenter
/// needs, plus the dynamic HDR metadata of its access unit (`native_decode::hdr`, cheap
/// because the parser already extracted it). `ten_bit` mirrors the session's negotiated
/// depth (8- or 10-bit 4:2:0); the presenter branch is format-shaped like the others.
#[derive(Clone, Copy, PartialEq)]
pub struct VkMeta {
    /// Display size (after SPS cropping): what is shown.
    pub width: i32,
    pub height: i32,
    /// Coded size (the output images' extent, before cropping).
    pub coded_width: i32,
    pub coded_height: i32,
    /// Whole-picture format of the leased output image.
    pub format: ash::vk::Format,
    pub ten_bit: bool,
    pub pts: i64,
    pub color_space: i32,
    pub color_range: i32,
    /// The AU's parsed VUI/sequence transfer characteristics (`AVCOL_TRC_*` values, as
    /// `FrameInfo` carries): 18 for HLG, 16 for PQ, 0 when the bitstream describes no
    /// colour. The presenter routes transfer 18 to its HLG plane-shader draw.
    pub color_trc: i32,
    pub centred_chroma: bool,
    /// HDR10+ first-window peak in nits, from the AU's SEI (`native_decode::hdr`).
    pub hdr10_plus_peak: Option<f32>,
    /// Dolby Vision RPU summary, from the AU's RPU (`native_decode::hdr`).
    pub dolby_vision: Option<crate::native_decode::hdr::DolbyVisionRaw>,
    /// Generation of the decoding session, stamped for logging/diagnostics only. It is
    /// NOT a presenter safety check (a dead session's picture is not detected by
    /// comparing generations): presenter safety comes from lease ownership, which keeps
    /// the output image from reuse until the picture goes.
    pub session_generation: u64,
}

impl std::fmt::Debug for VkMeta {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VkMeta")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("coded_width", &self.coded_width)
            .field("coded_height", &self.coded_height)
            .field("format", &self.format.as_raw())
            .field("ten_bit", &self.ten_bit)
            .field("pts", &self.pts)
            .field("color_space", &self.color_space)
            .field("color_range", &self.color_range)
            .field("color_trc", &self.color_trc)
            .field("centred_chroma", &self.centred_chroma)
            .field("hdr10_plus_peak", &self.hdr10_plus_peak)
            .field("dolby_vision", &self.dolby_vision)
            .field("session_generation", &self.session_generation)
            .finish()
    }
}

/// Picture metadata for a native D3D12VA picture: sizes and colour facts the presenter
/// needs. `ten_bit` is truthful from the parsed depth (10-bit pictures carry it), and
/// `format_name` names the leased resource's format (`"nv12"`/`"p010"` at 4:2:0,
/// `"ayuv"`/`"y410"` packed 4:4:4). The dynamic HDR facts come
/// from the access unit's SEI/RPU (`native_decode::hdr`, as parsed), whose absent VUI
/// transfer this phase does not mirror reads as colour transfer 0 (unspecified), as the
/// Vulkan rung's presenter treats a picture of unknown transfer.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct D3d12Meta {
    /// Display size (after SPS cropping): what is shown.
    pub width: i32,
    pub height: i32,
    /// Coded size (the leased pool resource's extent, before cropping).
    pub coded_width: i32,
    pub coded_height: i32,
    pub ten_bit: bool,
    /// Whole-picture format of the leased resource (`"nv12"`, `"p010"`, `"ayuv"` or
    /// `"y410"` here, pairing with `ten_bit` as the presenter's shape gate checks).
    pub format_name: &'static str,
    pub pts: i64,
    /// FFmpeg colour description of the stream (`AVCOL_SPC_*` values, as `FrameInfo` carries).
    pub color_space: i32,
    pub color_range: i32,
    pub color_trc: i32,
    pub centred_chroma: bool,
    /// HDR10+ first-window peak in nits, from the AU's SEI (`native_decode::hdr`).
    pub hdr10_plus_peak: Option<f32>,
    /// Dolby Vision RPU summary, from the AU's RPU (`native_decode::hdr`).
    pub dolby_vision: Option<crate::native_decode::hdr::DolbyVisionRaw>,
}

/// Picture metadata for a native V4L2 picture: sizes and colour facts the presenter
/// needs. `ten_bit` mirrors the capture depth (NV12 at 8 bit, P010 at 10 bit); the wired
/// rung opens 8-bit only (the EGL importer takes NV12 layers), and the presenter branch
/// refuses a 10-bit picture visibly if one arrives. The dynamic HDR facts come from the
/// access unit's SEI/RPU (`native_decode::hdr`), whose absent VUI transfer this phase
/// does not mirror reads as colour transfer 0 (unspecified), as the other native rungs'
/// presenters treat a picture of unknown transfer.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct V4l2Meta {
    /// Display size (after SPS cropping): what is shown.
    pub width: i32,
    pub height: i32,
    /// Coded size (the capture buffers' extent, before cropping).
    pub coded_width: i32,
    pub coded_height: i32,
    pub ten_bit: bool,
    pub pts: i64,
    /// FFmpeg colour description of the stream (`AVCOL_SPC_*` values, as `FrameInfo` carries).
    pub color_space: i32,
    pub color_range: i32,
    pub color_trc: i32,
    pub centred_chroma: bool,
    /// HDR10+ first-window peak in nits, from the AU's SEI (`native_decode::hdr`).
    pub hdr10_plus_peak: Option<f32>,
    /// Dolby Vision RPU summary, from the AU's RPU (`native_decode::hdr`).
    pub dolby_vision: Option<crate::native_decode::hdr::DolbyVisionRaw>,
    /// Generation of the decoding session (diagnostic only; presenter safety
    /// comes from the lease, not this stamp).
    pub session_generation: u64,
}

/// What the decoder hands the presenter: an FFmpeg frame, a direct macOS VideoToolbox
/// `CVPixelBufferRef`, a native Vulkan Video picture (leased session output image), a
/// native D3D12VA picture (leased shared output resource), a native V4L2 picture
/// (leased capture buffer), or
/// (PyroWave decoded on the GPU) a set of planes with the decode
/// timeline/fence value that says when they are final (0 when already final).
pub enum Picture {
    Frame(Frame),
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    VtPixelBuffer {
        buffer: crate::stream::macos_vt::native::RetainedPixelBuffer,
        meta: crate::stream::macos_vt::VtFrameMeta,
    },
    /// A picture decoded by the native Vulkan Video session into a leased output image:
    /// sampled in place by the presenter once it shares the session's device (see the
    /// presenter branch); the lease keeps the image from reuse until the picture goes.
    VkVideo {
        lease: std::sync::Arc<crate::native_decode::vk_decode::OutputLease>,
        meta: VkMeta,
    },
    /// A picture decoded by the native D3D12VA session into a leased shared output
    /// resource: the presenter waits the lease's fence, opens its shared handle as an
    /// `ID3D11Texture2D` on the presenter device and copies slice 0 into the video
    /// texture (the copied-D3D11VA downstream); the lease keeps the resource from reuse
    /// until the picture goes.
    #[cfg(windows)]
    D3d12Video {
        lease: crate::native_decode::d3d12_decode::OutputLease,
        meta: D3d12Meta,
    },
    /// A picture decoded by the native V4L2 session into a leased capture buffer: the
    /// presenter imports the lease's exported DMA-BUFs through the same EGL importer a
    /// VA-API picture's use (`upload_v4l2`, from the lease's descriptor); the lease keeps
    /// the buffer out of the driver until the picture goes.
    #[cfg(target_os = "linux")]
    V4l2Video {
        lease: crate::native_decode::v4l2_decode::OutputLease,
        meta: V4l2Meta,
    },
    /// A picture decoded by the native VA-API session into a leased pool surface, which
    /// the presenter imports as an FFmpeg VA-API picture's (`upload_vaapi`); the lease
    /// keeps the surface out of the pool until the picture goes. Carries the same
    /// [`V4l2Meta`] shape (both rungs present NV12 through the DMA-BUF importer). The
    /// lease holds the export's descriptor, so it is boxed to keep the variant as small
    /// as the others.
    #[cfg(target_os = "linux")]
    VaapiVideo {
        lease: Box<crate::native_decode::vaapi_decode::OutputLease>,
        meta: V4l2Meta,
    },
    GpuPlanes {
        lease: crate::stream::gpu_planes::Lease,
        fence_value: u64,
    },
    /// Frame already moved into `VideoTexture::held` without `av_frame_clone`.
    Taken,
}

impl Picture {
    /// The FFmpeg frame, for the pictures that are one.
    pub fn frame(&self) -> Option<&Frame> {
        match self {
            Self::Frame(frame) => Some(frame),
            _ => None,
        }
    }

    /// The size of a plain video picture (FFmpeg's, direct VideoToolbox's or a native decoder's) after
    /// the bitstream's own cropping, as FFmpeg has it. The alignment padding an encoder does not
    /// mark as such is still in it (`crop::visible_size`), the decoder's own is not.
    pub fn size(&self) -> Option<(i32, i32)> {
        match self {
            Self::Frame(frame) => {
                let info = frame.info();
                Some((info.width, info.height))
            }
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            Self::VtPixelBuffer { meta, .. } => Some((meta.width, meta.height)),
            Self::VkVideo { meta, .. } => Some((meta.width, meta.height)),
            #[cfg(windows)]
            Self::D3d12Video { meta, .. } => Some((meta.width, meta.height)),
            #[cfg(target_os = "linux")]
            Self::V4l2Video { meta, .. } | Self::VaapiVideo { meta, .. } => {
                Some((meta.width, meta.height))
            }
            _ => None,
        }
    }

    /// Whether this picture is a plain H.264/HEVC/AV1 video surface (FFmpeg, direct
    /// VideoToolbox, native Vulkan Video, or native D3D12VA).
    pub fn is_plain_video(&self) -> bool {
        match self {
            Self::Frame(_) => true,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            Self::VtPixelBuffer { .. } => true,
            Self::VkVideo { .. } => true,
            #[cfg(windows)]
            Self::D3d12Video { .. } => true,
            #[cfg(target_os = "linux")]
            Self::V4l2Video { .. } => true,
            #[cfg(target_os = "linux")]
            Self::VaapiVideo { .. } => true,
            _ => false,
        }
    }

    /// Moves the FFmpeg frame out of `self` without cloning its buffer references.
    pub fn take_frame(&mut self) -> Option<Frame> {
        matches!(self, Self::Frame(_)).then(|| match std::mem::replace(self, Self::Taken) {
            Self::Frame(frame) => frame,
            _ => unreachable!(),
        })
    }

    /// Moves a direct VideoToolbox `CVPixelBufferRef` and its metadata out of `self`.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    pub fn take_vt(
        &mut self,
    ) -> Option<(
        crate::stream::macos_vt::native::RetainedPixelBuffer,
        crate::stream::macos_vt::VtFrameMeta,
    )> {
        matches!(self, Self::VtPixelBuffer { .. }).then(|| {
            match std::mem::replace(self, Self::Taken) {
                Self::VtPixelBuffer { buffer, meta } => (buffer, meta),
                _ => unreachable!(),
            }
        })
    }

    /// Moves a native Vulkan Video lease and its metadata out of `self`.
    pub fn take_vk(
        &mut self,
    ) -> Option<(
        std::sync::Arc<crate::native_decode::vk_decode::OutputLease>,
        VkMeta,
    )> {
        matches!(self, Self::VkVideo { .. }).then(|| {
            match std::mem::replace(self, Self::Taken) {
                Self::VkVideo { lease, meta } => (lease, meta),
                _ => unreachable!(),
            }
        })
    }

    /// The native Vulkan Video lease, for a presenter that borrows the picture.
    pub fn vk_lease(&self) -> Option<&std::sync::Arc<crate::native_decode::vk_decode::OutputLease>>
    {
        match self {
            Self::VkVideo { lease, .. } => Some(lease),
            _ => None,
        }
    }

    /// Moves a native D3D12VA lease and its metadata out of `self`.
    #[cfg(windows)]
    pub fn take_d3d12(
        &mut self,
    ) -> Option<(crate::native_decode::d3d12_decode::OutputLease, D3d12Meta)> {
        matches!(self, Self::D3d12Video { .. }).then(|| {
            match std::mem::replace(self, Self::Taken) {
                Self::D3d12Video { lease, meta } => (lease, meta),
                _ => unreachable!(),
            }
        })
    }

    /// The native D3D12VA lease, for a presenter that borrows the picture.
    #[cfg(windows)]
    pub fn d3d12_lease(&self) -> Option<&crate::native_decode::d3d12_decode::OutputLease> {
        match self {
            Self::D3d12Video { lease, .. } => Some(lease),
            _ => None,
        }
    }

    /// Moves a native V4L2 lease and its metadata out of `self`.
    #[cfg(target_os = "linux")]
    pub fn take_v4l2(
        &mut self,
    ) -> Option<(crate::native_decode::v4l2_decode::OutputLease, V4l2Meta)> {
        matches!(self, Self::V4l2Video { .. }).then(|| {
            match std::mem::replace(self, Self::Taken) {
                Self::V4l2Video { lease, meta } => (lease, meta),
                _ => unreachable!(),
            }
        })
    }

    /// The native V4L2 lease, for a presenter that borrows the picture.
    #[cfg(target_os = "linux")]
    pub fn v4l2_lease(&self) -> Option<&crate::native_decode::v4l2_decode::OutputLease> {
        match self {
            Self::V4l2Video { lease, .. } => Some(lease),
            _ => None,
        }
    }

    /// Moves a native VA-API lease and its metadata out of `self`.
    #[cfg(target_os = "linux")]
    pub fn take_vaapi(
        &mut self,
    ) -> Option<(
        Box<crate::native_decode::vaapi_decode::OutputLease>,
        V4l2Meta,
    )> {
        matches!(self, Self::VaapiVideo { .. }).then(|| match std::mem::replace(self, Self::Taken) {
            Self::VaapiVideo { lease, meta } => (lease, meta),
            _ => unreachable!(),
        })
    }

    /// The native VA-API lease, for a presenter that borrows the picture.
    #[cfg(target_os = "linux")]
    pub fn vaapi_lease(&self) -> Option<&crate::native_decode::vaapi_decode::OutputLease> {
        match self {
            Self::VaapiVideo { lease, .. } => Some(lease.as_ref()),
            _ => None,
        }
    }

    pub fn is_taken(&self) -> bool {
        // A refused present may be retried after a texture reset. A plane
        // set handed to the pass or released after a copy is no longer ours.
        match self {
            Self::Taken => true,
            Self::GpuPlanes { lease, .. } => lease.is_taken(),
            _ => false,
        }
    }

    pub fn format_name(&self) -> String {
        match self {
            Self::Frame(frame) => frame.format_name(),
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            Self::VtPixelBuffer { .. } => "videotoolbox (direct)".into(),
            Self::VkVideo { .. } => "native vulkan video (direct)".into(),
            #[cfg(windows)]
            Self::D3d12Video { .. } => "d3d12va (direct)".into(),
            #[cfg(target_os = "linux")]
            Self::V4l2Video { .. } => "v4l2 (direct)".into(),
            #[cfg(target_os = "linux")]
            Self::VaapiVideo { .. } => "vaapi (direct)".into(),
            Self::GpuPlanes { .. } => "PyroWave GPU planes".into(),
            Self::Taken => "taken".into(),
        }
    }
}
