//! Draws hardware-decoded pictures straight into SDL's back buffer on Windows, instead of
//! handing SDL a video texture to draw.
//!
//! Ported from Moonlight V+ PC's D3D11 renderer (d3d11va.cpp): the pass reads the picture from
//! its slice of the decoder's texture array through shader resource views, so the per-frame copy
//! into the video texture goes away. V+ bound those textures on Intel GPUs and copied elsewhere
//! (moonlight-qt issue 1304), but binding them removed Intel's device while the decoder wrote
//! other slices of the same array (Nightjar #112): every GPU copies by default now, and
//! `NIGHTJAR_D3D11_BIND=1` or `=0` overrides that, as V+'s `D3D11VA_FORCE_BIND` does. Without
//! binding the pass reads the copy in SDL's video texture. Its color conversion follows SDL's
//! D3D11 shaders, so a picture looks the same as SDL draws it (except that it puts 4:2:0 chroma
//! where the stream says, on the left luma sample unless it says otherwise, and SDL always in the
//! middle), but its tone map takes the content
//! peak per frame: from the stream's Dolby Vision RPU (profiles 8.1 and 10.1 have an HDR10 base
//! layer, drawn as PQ), else its HDR10+ metadata, else measured on the picture, as V+'s libplacebo
//! renderer does (plvk.cpp, with libplacebo's peak detection defaults: 20 frames of smoothing,
//! scene changes at 1 and 3 dB). HLG pictures go through BT.2100's inverse OETF and OOTF for the
//! display's peak, SDL has no HLG. `NIGHTJAR_D3D11_PASS=0` leaves drawing to SDL, as before.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_WAS_STILL_DRAWING, IDXGIDevice};
use windows::core::{Interface, PCSTR, s};

use super::d3d11::compile;
use super::frame_gen_d3d11::Source;
use super::frame_gen_d3d11::draw::{self, Inputs, Moved};

const BINS: usize = 256;
/// The share of sampled pixels allowed above the measured peak (libplacebo's 99.995th percentile).
const ABOVE_PEAK: f64 = 0.00005;
/// Consecutive histogram read-back failures after which measuring the content peak stops for
/// this stream: a persistently failing `Map` must not log (or keep probing) every frame.
const HISTOGRAM_FAILURE_LIMIT: u32 = 5;

/// Whether the pass draws the pictures (`NIGHTJAR_D3D11_PASS=0` leaves it to SDL).
pub fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| pass_wanted(std::env::var("NIGHTJAR_D3D11_PASS").ok().as_deref()))
}

fn pass_wanted(setting: Option<&str>) -> bool {
    setting.map(str::trim) != Some("0")
}

/// Whether the decoder's textures are made readable by shaders, so the pass reads them in place.
pub fn bind_decoder_textures(device: &ID3D11Device) -> bool {
    // SAFETY: Plain DXGI queries on a live device.
    let vendor = unsafe {
        device
            .cast::<IDXGIDevice>()
            .and_then(|d| d.GetAdapter())
            .and_then(|a| a.GetDesc())
    }
    .map_or(0, |desc| desc.VendorId);
    let bind = binds(
        vendor,
        enabled(),
        std::env::var("NIGHTJAR_D3D11_BIND").ok().as_deref(),
    );
    eprintln!(
        "nightjar: decoder texture access: {}",
        if bind { "bind" } else { "copy" }
    );
    bind
}

fn binds(_vendor: u32, pass: bool, setting: Option<&str>) -> bool {
    if !pass {
        return false;
    }
    // Nightjar #112: binding a slice of the decoder's texture array to the pass while the D3D11VA
    // decoder wrote other slices of it removed Intel's device (DXGI_ERROR_DEVICE_REMOVED), the
    // one vendor V+ bound by default. Every GPU copies unless asked to bind.
    setting.map(str::trim) == Some("1")
}

/// One-line startup label for the Windows D3D11 presentation path.
pub fn win_perf_mode_label(directflip_waitable: bool) -> &'static str {
    if directflip_waitable {
        "d3d11-copy + directflip-waitable"
    } else {
        "d3d11-copy + default-dxgi"
    }
}

/// The luma and chroma views of slice `slice` of `texture`, ten or eight bits a channel.
///
/// # Safety
/// `texture` must be a live NV12 or P010 texture array on `device`.
unsafe fn create_views(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    slice: u32,
    ten_bit: bool,
) -> Result<Planes, String> {
    let formats = if ten_bit {
        [DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM]
    } else {
        [DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM]
    };
    let mut made: Planes = [None, None];
    for (view, format) in made.iter_mut().zip(formats) {
        // SAFETY: `texture` is a live picture texture on `device`, and each view covers one slice.
        unsafe {
            device.CreateShaderResourceView(texture, Some(&D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: format, ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: slice, ArraySize: 1 } },
            }), Some(view)).map_err(|e| {
                // The device's own reason names what the call's failure cannot (a TDR, a driver
                // reset, a removed adapter), so a lost stream is diagnosable from its log.
                let reason = device.GetDeviceRemovedReason();
                format!("cannot read slice {slice} of the picture texture: {e} (device reason {reason:?})")
            })?;
        }
    }
    Ok(made)
}

/// The picture to draw: `texture` is an NV12 or P010 texture (array) and `slice` the picture's
/// slice in it.
#[derive(Clone, Copy)]
pub struct Picture {
    pub texture: *mut c_void,
    pub slice: u32,
    pub size: (u32, u32),
    pub ten_bit: bool,
    pub full_range: bool,
    /// 0 BT.601, 1 BT.709, 2 BT.2020.
    pub matrix: u32,
    pub transfer: Transfer,
    /// The stream puts chroma midway between two luma columns, not on the left one.
    pub centred_chroma: bool,
}

/// How a picture's codes map to light: SDR gamma, PQ (SMPTE ST 2084) or HLG (ARIB STD-B67).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Sdr,
    Pq,
    Hlg,
}

/// What the back buffer wants: scRGB (`linear`) or sRGB (with optional 8-bit ordered dither
/// for 10-bit pictures), SDL's color scale (with the SDR white level) and the display's headroom
/// over SDR white.
#[derive(Clone, Copy)]
pub struct Output {
    pub linear: bool,
    pub dither_8bit: bool,
    pub color_scale: f32,
    pub headroom: f32,
}

/// What the tone map knows of an HDR picture: the SDR white in nits, the frame's Dolby Vision and
/// HDR10+ peaks and the stream's static peak (MaxCLL or the mastering display's), in nits.
#[derive(Clone, Copy, Default)]
pub struct Tone {
    pub white_nits: f32,
    pub dolby_vision: Option<f32>,
    pub hdr10_plus: Option<f32>,
    pub static_peak: Option<f32>,
}

/// Nits of a PQ code value (SMPTE ST 2084).
pub fn pq_nits(code: f64) -> f64 {
    let p = code.clamp(0.0, 1.0).powf(1.0 / 78.84375);
    10000.0 * ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.1593017578125)
}

pub use super::hlg::hlg_display;
#[cfg(test)]
pub use super::hlg::{HlgDisplay, hlg_nits};
pub use super::tone_map::{PeakSource, content_peak, tonemap_factors};

/// The peak in nits of a maxRGB histogram over PQ codes: the top of the bin under which all but
/// `ABOVE_PEAK` of the samples lie. None for an empty histogram.
pub fn histogram_peak(histogram: &[u32]) -> Option<f32> {
    let total: u64 = histogram.iter().map(|&n| u64::from(n)).sum();
    if total == 0 {
        return None;
    }
    let allowed = (total as f64 * ABOVE_PEAK) as u64;
    let mut above = 0u64;
    for (bin, &count) in histogram.iter().enumerate().rev() {
        above += u64::from(count);
        if above > allowed {
            return Some(pq_nits((bin + 1) as f64 / histogram.len() as f64) as f32);
        }
    }
    None
}

/// Smooths the measured peak over frames and follows scene changes at once.
#[derive(Default)]
pub struct PeakTracker {
    smoothed: Option<f32>,
}

impl PeakTracker {
    const PERIOD: f32 = 20.0;
    const SCENE_LOW_DB: f32 = 1.0;
    const SCENE_HIGH_DB: f32 = 3.0;

    pub fn update(&mut self, measured: f32) -> f32 {
        let next = match self.smoothed {
            None => measured,
            Some(smoothed) => {
                let db = 10.0 * (measured.max(smoothed) / measured.min(smoothed).max(1e-3)).log10();
                let slow = 1.0 / Self::PERIOD;
                let weight = slow
                    + (1.0 - slow)
                        * ((db - Self::SCENE_LOW_DB) / (Self::SCENE_HIGH_DB - Self::SCENE_LOW_DB))
                            .clamp(0.0, 1.0);
                smoothed + (measured - smoothed) * weight
            }
        };
        self.smoothed = Some(next);
        next
    }

    pub fn value(&self) -> Option<f32> {
        self.smoothed
    }
}

/// The luma and chroma views of a picture.
type Planes = [Option<ID3D11ShaderResourceView>; 2];

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Constants {
    picture: [f32; 2],
    texture: [f32; 2],
    _unused: f32,
    flags: u32,
    sdr_white: f32,
    color_scale: f32,
    tonemap: [f32; 2],
    /// The HLG display's peak in nits and system gamma.
    hlg: [f32; 2],
    /// Frame Warp's rows (`WarpDraw::row`, `WarpDraw::lens_row`, `WarpDraw::v2_row`).
    warp: [f32; 4],
    warp_lens: [f32; 4],
    warp_v2: [f32; 4],
}

fn free_staging_slot(
    pending: &std::collections::VecDeque<(usize, u64)>,
    total: usize,
) -> Option<usize> {
    (0..total).find(|slot| !pending.iter().any(|(busy, _)| busy == slot))
}

fn finish_pending_histogram(
    pending: &mut std::collections::VecDeque<(usize, u64)>,
    current_generation: u64,
    tracker: &mut PeakTracker,
    counts: Option<&[u32]>,
) {
    if let Some((_, generation)) = pending.pop_front()
        && generation == current_generation
        && let Some(peak) = counts.and_then(histogram_peak)
    {
        tracker.update(peak);
    }
}

fn flags(picture: &Picture, output: &Output, tonemap: bool) -> u32 {
    u32::from(picture.ten_bit)
        | u32::from(picture.full_range) << 1
        | (picture.matrix & 3) << 2
        | u32::from(picture.transfer == Transfer::Pq) << 4
        | u32::from(output.linear) << 5
        | u32::from(tonemap) << 6
        | u32::from(picture.transfer == Transfer::Hlg) << 7
        | u32::from(picture.centred_chroma) << 8
        | u32::from(!output.linear && output.dither_8bit) << 9
}

/// Decoder texture descriptions, asked once per texture and cached across the shared texture ring.
/// The references keep each cached texture alive so no other texture takes its address while cached.
#[derive(Default)]
pub(super) struct KeptDesc {
    kept: Vec<(usize, ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
    /// How often a texture was asked (a test counts it).
    #[cfg(test)]
    pub(super) queries: u32,
}

impl KeptDesc {
    /// `texture`'s description, from the ring cache when seen before.
    pub(super) fn of(&mut self, texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
        let key = texture.as_raw() as usize;
        if let Some((_, _, desc)) = self.kept.iter().find(|(kept, _, _)| *kept == key) {
            return *desc;
        }
        #[cfg(test)]
        {
            self.queries += 1;
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: A live texture.
        unsafe { texture.GetDesc(&mut desc) };
        if self.kept.len() >= 32 {
            self.kept.remove(0);
        }
        self.kept.push((key, texture.clone(), desc));
        desc
    }

    /// Lets go of the kept textures (a new stream, or the device goes).
    pub(super) fn clear(&mut self) {
        self.kept.clear();
    }
}

/// Cached SRVs for one `ID3D11Texture2D` in the shared texture ring.
type TextureViews = (
    usize,
    ID3D11Texture2D,
    std::collections::HashMap<u32, Planes>,
);

/// The pass. It records on a deferred context, so SDL's cached immediate-context state holds.
pub struct Direct {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    deferred: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    compute: ID3D11ComputeShader,
    sampler: [Option<ID3D11SamplerState>; 1],
    constants: [Option<ID3D11Buffer>; 1],
    /// Contents of this pass's private buffer after the last executed command list.
    uploaded: Option<Constants>,
    #[cfg(test)]
    constant_writes: usize,
    histogram: ID3D11Buffer,
    histogram_view: ID3D11UnorderedAccessView,
    /// Read-back copies of the histogram, measured in turn and read once the GPU is done.
    staging: [ID3D11Buffer; 3],
    /// `(staging_slot, generation)` entries in flight on the GPU.
    pending: std::collections::VecDeque<(usize, u64)>,
    /// Incremented in [`Self::reset`] so histograms from a previous stream are ignored on read-back.
    generation: u64,
    /// Cached shader resource views per texture across the shared texture ring (all sharing `ten_bit`).
    views: Option<(bool, Vec<TextureViews>)>,
    /// What the picture's texture was last asked for.
    facts: KeptDesc,
    /// Last `pipeline::decoder_generation()` seen; advancing clears `views` and `facts`.
    decoder_generation: u64,
    /// Last `DecodeBridge` id seen; changing clears `views` and `facts`.
    bridge_id: Option<u64>,
    tracker: PeakTracker,
    source: Option<PeakSource>,
    /// Consecutive histogram read-back failures; measuring stops at [`HISTOGRAM_FAILURE_LIMIT`].
    histogram_failures: u32,
    /// Measuring stopped after too many consecutive failures, until the next stream (`reset`).
    histogram_disabled: bool,
    /// The notice queued when measuring stopped, taken once by the caller to show.
    histogram_failure_notice: Option<String>,
    /// Frame Warp's HUD mask (`t2`).
    mask: super::frame_warp::D3d11Mask,
    /// Cuts at the scissor rectangle, for the magnifier; made when that is first open.
    scissored: Option<ID3D11RasterizerState>,
    /// The next draws are of a predicted picture; None draws the picture as it came.
    pub(super) moved: Option<Moved>,
    /// The pixel shader for those with what it reads, made for the first.
    moving: Option<(ID3D11PixelShader, Inputs)>,
}

/// Counts one histogram read-back failure against `failures`, tripping `disabled` at
/// [`HISTOGRAM_FAILURE_LIMIT`]. Returns true only for the failure that trips it, so the
/// caller logs and queues its notice exactly once. A success resets `failures` to 0.
fn note_histogram_failure(failures: &mut u32, disabled: &mut bool) -> bool {
    if *disabled {
        return false;
    }
    *failures = failures.saturating_add(1);
    if *failures >= HISTOGRAM_FAILURE_LIMIT {
        *disabled = true;
        return true;
    }
    false
}

const SOURCE: &[u8] = include_bytes!("../direct.hlsl");
/// The entry points of [`SOURCE`] with their profiles.
const VERTEX: (PCSTR, PCSTR) = (s!("vertex"), s!("vs_5_0"));
const DRAW: (PCSTR, PCSTR) = (s!("draw"), s!("ps_5_0"));
const PEAK: (PCSTR, PCSTR) = (s!("peak"), s!("cs_5_0"));

/// Compiles what [`Direct::new`] needs on a thread of its own, once per process. Call it as a
/// client starts to connect: the first picture then finds the shaders ready instead of waiting
/// for the compiler, which held it for more than 100 ms while the next ones were thrown away.
pub fn compile_ahead() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("ShaderCompile".into())
            .spawn(|| {
                // The largest one first. An error is `Direct::new`'s to report.
                for (entry, profile) in [DRAW, PEAK, VERTEX] {
                    // SAFETY: NUL-terminated literals.
                    let _ = unsafe { compile(SOURCE, entry, profile) };
                }
            });
        if let Err(error) = spawned {
            eprintln!("nightjar: the presenter's shaders are not compiled ahead: {error}");
        }
    });
}

/// The pixel shader for a predicted picture, compiled once a process.
pub(super) fn compile_moving() -> Result<windows::Win32::Graphics::Direct3D::ID3DBlob, String> {
    // SAFETY: NUL-terminated literals.
    unsafe { compile(&draw::source(SOURCE), DRAW.0, DRAW.1) }
        .map_err(|e| format!("the predicted picture's shader does not compile: {e}"))
}

impl Direct {
    /// # Safety
    /// `device` must be the renderer's live device, used on this thread.
    pub unsafe fn new(device: &ID3D11Device) -> Result<Self, String> {
        fn fail(what: &'static str) -> impl Fn(windows::core::Error) -> String {
            move |e| format!("{what}: {e}")
        }
        // SAFETY: caller guarantees `device` is the renderer's live device on this thread.
        unsafe {
            let blob = |code: &windows::Win32::Graphics::Direct3D::ID3DBlob| {
                std::slice::from_raw_parts(
                    code.GetBufferPointer().cast::<u8>(),
                    code.GetBufferSize(),
                )
                .to_vec()
            };
            let vertex_code = blob(
                &compile(SOURCE, VERTEX.0, VERTEX.1)
                    .map_err(fail("the vertex shader does not compile"))?,
            );
            let pixel_code = blob(
                &compile(SOURCE, DRAW.0, DRAW.1)
                    .map_err(fail("the pixel shader does not compile"))?,
            );
            let compute_code = blob(
                &compile(SOURCE, PEAK.0, PEAK.1)
                    .map_err(fail("the peak shader does not compile"))?,
            );
            let (mut vertex, mut pixel, mut compute) = (None, None, None);
            device
                .CreateVertexShader(&vertex_code, None, Some(&mut vertex))
                .map_err(fail("CreateVertexShader"))?;
            device
                .CreatePixelShader(&pixel_code, None, Some(&mut pixel))
                .map_err(fail("CreatePixelShader"))?;
            device
                .CreateComputeShader(&compute_code, None, Some(&mut compute))
                .map_err(fail("CreateComputeShader"))?;
            let mut sampler = None;
            device
                .CreateSamplerState(
                    &D3D11_SAMPLER_DESC {
                        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                        ComparisonFunc: D3D11_COMPARISON_NEVER,
                        MaxLOD: f32::MAX,
                        ..Default::default()
                    },
                    Some(&mut sampler),
                )
                .map_err(fail("CreateSamplerState"))?;
            let mut constants = None;
            device
                .CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: std::mem::size_of::<Constants>() as u32,
                        Usage: D3D11_USAGE_DYNAMIC,
                        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut constants),
                )
                .map_err(fail("the constant buffer"))?;
            let bytes = (BINS * 4) as u32;
            let mut histogram = None;
            device
                .CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: bytes,
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
                        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut histogram),
                )
                .map_err(fail("the histogram"))?;
            let histogram = histogram.unwrap();
            let mut histogram_view = None;
            device
                .CreateUnorderedAccessView(
                    &histogram,
                    Some(&D3D11_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Buffer: D3D11_BUFFER_UAV {
                                FirstElement: 0,
                                NumElements: BINS as u32,
                                Flags: D3D11_BUFFER_UAV_FLAG_RAW.0 as u32,
                            },
                        },
                    }),
                    Some(&mut histogram_view),
                )
                .map_err(fail("the histogram view"))?;
            let staging = |_| {
                let mut buffer = None;
                device
                    .CreateBuffer(
                        &D3D11_BUFFER_DESC {
                            ByteWidth: bytes,
                            Usage: D3D11_USAGE_STAGING,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            ..Default::default()
                        },
                        None,
                        Some(&mut buffer),
                    )
                    .map(|_| buffer.unwrap())
                    .map_err(fail("the histogram read-back"))
            };
            let staging = [staging(0)?, staging(1)?, staging(2)?];
            let mut deferred = None;
            device
                .CreateDeferredContext(0, Some(&mut deferred))
                .map_err(fail("CreateDeferredContext"))?;
            Ok(Self {
                device: device.clone(),
                context: device
                    .GetImmediateContext()
                    .map_err(fail("GetImmediateContext"))?,
                deferred: deferred.unwrap(),
                vertex: vertex.unwrap(),
                pixel: pixel.unwrap(),
                compute: compute.unwrap(),
                sampler: [sampler],
                constants: [constants],
                scissored: None,
                moved: None,
                moving: None,
                uploaded: None,
                #[cfg(test)]
                constant_writes: 0,
                histogram,
                histogram_view: histogram_view.unwrap(),
                staging,
                pending: Default::default(),
                generation: 0,
                views: None,
                facts: KeptDesc::default(),
                decoder_generation: super::pipeline::decoder_generation(),
                bridge_id: None,
                tracker: PeakTracker::default(),
                source: None,
                histogram_failures: 0,
                histogram_disabled: false,
                histogram_failure_notice: None,
                mask: Default::default(),
            })
        }
    }

    /// Forgets the stream's measured peak and views (a new picture stream follows).
    pub fn reset(&mut self) {
        self.uploaded = None;
        self.generation = self.generation.wrapping_add(1);
        self.tracker = PeakTracker::default();
        self.source = None;
        self.histogram_failures = 0;
        self.histogram_disabled = false;
        self.histogram_failure_notice = None;
        self.views = None;
        self.facts.clear();
        self.decoder_generation = super::pipeline::decoder_generation();
        self.bridge_id = None;
    }

    /// The notice queued when HDR peak measurement stopped after repeated read-back
    /// failures, taken once. The caller that owns the stream's notices shows it (the pass
    /// itself has no notice path); `None` while measuring runs or once taken.
    pub fn take_histogram_failure_notice(&mut self) -> Option<String> {
        self.histogram_failure_notice.take()
    }

    /// Clears cached decoder texture SRVs (`views`) and descriptions (`facts`) whenever the
    /// decoder generation advances or the active `DecodeBridge` changes, releasing strong COM
    /// references to textures from the replaced decoder/bridge immediately.
    pub fn sync_decoder_generation(&mut self, generation: u64, bridge_id: Option<u64>) {
        if self.decoder_generation != generation || self.bridge_id != bridge_id {
            self.decoder_generation = generation;
            self.bridge_id = bridge_id;
            self.views = None;
            self.facts.clear();
        }
    }

    /// No-op: back-buffer RTVs are acquired transiently after `SDL_FlushRenderer` and dropped
    /// immediately after `ExecuteCommandList`, so nothing is retained across flushes or presents.
    pub fn release_back_buffer(&mut self) {}

    /// Converts `picture` to RGB in `target` (its whole size), for what SDL draws or upscales
    /// instead of a picture its own shaders would decode wrongly: 10-bit SDR as gamma-coded RGB
    /// (or linear scRGB when `linear` is true for a linear renderer), and HLG as linear light
    /// relative to SDR white (scRGB) for a display with `headroom` over SDR white at `white_nits`.
    ///
    /// # Safety
    /// As `draw`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn convert(
        &mut self,
        target: &ID3D11RenderTargetView,
        size: (u32, u32),
        picture: &Picture,
        linear: bool,
        white_nits: f32,
        headroom: f32,
        lock: impl FnMut(&mut dyn FnMut()),
    ) -> Result<(), String> {
        let gen_now = super::pipeline::decoder_generation();
        if self.decoder_generation != gen_now {
            self.decoder_generation = gen_now;
            self.views = None;
            self.facts.clear();
        }
        let hlg = picture.transfer == Transfer::Hlg;
        let output = Output {
            linear: hlg || linear,
            dither_8bit: false,
            color_scale: 1.0,
            headroom: if hlg { headroom } else { 1.0 },
        };
        let tone = Tone {
            white_nits,
            ..Tone::default()
        };
        // SAFETY: caller upholds `draw` contract.
        unsafe {
            self.draw(
                target,
                [0.0, 0.0, size.0 as f32, size.1 as f32],
                picture,
                output,
                tone,
                lock,
            )
        }
    }

    /// The smoothed measured peak in nits, once one is in.
    #[cfg(test)]
    pub fn measured_peak(&self) -> Option<f32> {
        self.tracker.value()
    }

    /// The luma and chroma views of `picture`'s slice. `lock` runs work under the decoder's
    /// context lock when the picture is the decoder's texture.
    unsafe fn views(
        &mut self,
        picture: &Picture,
        lock: &mut dyn FnMut(&mut dyn FnMut()),
    ) -> Result<Planes, String> {
        let key = picture.texture as usize;
        if !self
            .views
            .as_ref()
            .is_some_and(|(ten, _)| *ten == picture.ten_bit)
        {
            self.views = Some((picture.ten_bit, Vec::new()));
        }
        let (_, entries) = self.views.as_mut().unwrap();
        // SAFETY: caller guarantees `picture.texture` is a live `ID3D11Texture2D` on `self.device`.
        let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&picture.texture) }
            .ok_or("no picture texture")?;
        let pos = match entries.iter().position(|(t, _, _)| *t == key) {
            Some(pos) => pos,
            None => {
                if entries.len() >= 32 {
                    entries.remove(0);
                }
                entries.push((key, texture.clone(), Default::default()));
                entries.len() - 1
            }
        };
        let (_, _, views) = &mut entries[pos];
        if let Some(found) = views.get(&picture.slice) {
            return Ok(found.clone());
        }
        let (device, slice, ten_bit) = (&self.device, picture.slice, picture.ten_bit);
        let mut made: Result<Planes, String> = Err("the picture's views were not made".into());
        // A view of the decoder's texture made beside its own use of the device removed Intel's
        // device (Nightjar #112): it is made under the lock FFmpeg holds while it decodes.
        // SAFETY: runs under caller's decoder context lock on this thread.
        lock(&mut || made = unsafe { create_views(device, texture, slice, ten_bit) });
        let made = made?;
        views.insert(picture.slice, made.clone());
        Ok(made)
    }

    /// Reads the histograms the GPU has finished, oldest first, into the tracker.
    unsafe fn collect(&mut self) {
        while let Some(&(slot, generation)) = self.pending.front() {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: `self.staging[slot]` is a valid staging buffer on `self.context`.
            unsafe {
                match self.context.Map(
                    &self.staging[slot],
                    0,
                    D3D11_MAP_READ,
                    D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                    Some(&mut mapped),
                ) {
                    Ok(()) => {
                        let counts = (generation == self.generation).then(|| {
                            // Read once, into the stack: no allocation per picture.
                            let mut counts = [0u32; BINS];
                            counts.copy_from_slice(std::slice::from_raw_parts(
                                mapped.pData.cast::<u32>(),
                                BINS,
                            ));
                            counts
                        });
                        self.context.Unmap(&self.staging[slot], 0);
                        self.histogram_failures = 0;
                        finish_pending_histogram(
                            &mut self.pending,
                            self.generation,
                            &mut self.tracker,
                            counts.as_ref().map(|c| c.as_slice()),
                        );
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => break,
                    Err(e) => {
                        self.pending.pop_front();
                        // First failure in a run is logged with its error; after
                        // HISTOGRAM_FAILURE_LIMIT in a row measuring stops for this stream
                        // (the `measure` gate in `draw_warped`), so a persistently failing
                        // Map neither spams the log per frame nor keeps being probed, and
                        // the notice below says the tone map now uses the static peak.
                        let crossed = note_histogram_failure(
                            &mut self.histogram_failures,
                            &mut self.histogram_disabled,
                        );
                        if self.histogram_failures == 1 {
                            eprintln!(
                                "nightjar: reading the HDR peak histogram failed: {e} (further failures counted, not printed)"
                            );
                        }
                        if crossed {
                            eprintln!(
                                "nightjar: HDR peak measurement disabled after {} consecutive failures; tone mapping uses the stream's static peak",
                                self.histogram_failures
                            );
                            self.histogram_failure_notice = Some(format!(
                                "Measuring the HDR peak failed {} times in a row, so it was turned off; tone mapping uses the PC's static HDR peak.",
                                self.histogram_failures
                            ));
                        }
                    }
                }
            }
        }
    }

    /// Draws `picture` into `target` at `viewport` (x, y, width, height). `lock` runs work under
    /// the decoder's context lock when the picture is the decoder's texture: the submit below,
    /// and the views of a slice not seen before.
    ///
    /// # Safety
    /// The picture texture and the target must belong to this pass's device, on this thread.
    pub unsafe fn draw(
        &mut self,
        target: &ID3D11RenderTargetView,
        viewport: [f32; 4],
        picture: &Picture,
        output: Output,
        tone: Tone,
        lock: impl FnMut(&mut dyn FnMut()),
    ) -> Result<(), String> {
        // SAFETY: caller upholds `draw_warped` contract.
        unsafe {
            self.draw_warped(
                target,
                viewport,
                picture,
                output,
                tone,
                &super::frame_warp::WarpDraw::default(),
                lock,
            )
        }
    }

    /// `draw` with the picture shifted by Frame Warp's `warp`.
    ///
    /// # Safety
    /// As `draw`.
    #[allow(clippy::too_many_arguments)] // `draw`'s arguments plus the warp
    pub unsafe fn draw_warped(
        &mut self,
        target: &ID3D11RenderTargetView,
        viewport: [f32; 4],
        picture: &Picture,
        output: Output,
        tone: Tone,
        warp: &super::frame_warp::WarpDraw,
        lock: impl FnMut(&mut dyn FnMut()),
    ) -> Result<(), String> {
        // SAFETY: the caller's contract.
        unsafe { self.draw_cut(target, viewport, picture, output, tone, warp, None, lock) }
    }

    /// `draw_warped`, with `clip` only the pixels inside it (left, top, right, bottom): the same
    /// picture once more, which measures nothing and takes no newer peak than its first draw.
    ///
    /// # Safety
    /// As `draw`.
    #[allow(clippy::too_many_arguments)] // `draw_warped`'s arguments plus the clip
    unsafe fn draw_cut(
        &mut self,
        target: &ID3D11RenderTargetView,
        viewport: [f32; 4],
        picture: &Picture,
        output: Output,
        tone: Tone,
        warp: &super::frame_warp::WarpDraw,
        clip: Option<[i32; 4]>,
        mut lock: impl FnMut(&mut dyn FnMut()),
    ) -> Result<(), String> {
        // SAFETY: caller guarantees `target` and `picture.texture` belong to `self.device` on this thread.
        unsafe {
            let planes = self.views(picture, &mut lock)?;
            let desc = self
                .facts
                .of(ID3D11Texture2D::from_raw_borrowed(&picture.texture)
                    .ok_or("no picture texture")?);
            let texture_size = (desc.Width, desc.Height);
            if clip.is_none() {
                self.collect();
            }
            let pq = picture.transfer == Transfer::Pq;
            let measure = pq
                && clip.is_none()
                && tone.dolby_vision.is_none()
                && tone.hdr10_plus.is_none()
                && tone
                    .static_peak
                    .is_none_or(|s| tonemap_factors(s, tone.white_nits, output.headroom).is_some());
            let (peak, white, source, hlg) = match picture.transfer {
                Transfer::Pq => {
                    let (peak, source) = content_peak(
                        tone.dolby_vision,
                        tone.hdr10_plus,
                        self.tracker.value(),
                        tone.static_peak,
                    );
                    (peak, tone.white_nits, source, [0.0; 2])
                }
                Transfer::Hlg => {
                    let display = hlg_display(output.headroom, tone.white_nits);
                    (
                        Some(display.peak),
                        display.white,
                        PeakSource::Hlg,
                        [display.peak, display.gamma],
                    )
                }
                Transfer::Sdr => (None, tone.white_nits, PeakSource::None, [0.0; 2]),
            };
            if picture.transfer != Transfer::Sdr && self.source != Some(source) {
                let peak = peak.map_or(String::new(), |peak| format!(", peak {peak:.0} nits"));
                eprintln!(
                    "nightjar: HDR tone mapping follows {}{peak}",
                    source.describe()
                );
                self.source = Some(source);
            }
            let factors = peak.and_then(|peak| tonemap_factors(peak, white, output.headroom));
            let mask = self.mask.view(&self.device, warp);
            let constants = Constants {
                picture: [picture.size.0 as f32, picture.size.1 as f32],
                texture: [texture_size.0 as f32, texture_size.1 as f32],
                _unused: 0.0,
                flags: flags(picture, &output, factors.is_some()),
                sdr_white: white.max(1e-3),
                color_scale: output.color_scale,
                tonemap: factors.map_or([0.0; 2], |(a, b)| [a, b]),
                hlg,
                warp: warp.row(mask.is_some()),
                warp_lens: warp.lens_row(),
                warp_v2: warp.v2_row(),
            };
            if clip.is_some() {
                self.make_scissored()?;
            }
            let c = &self.deferred;
            c.ClearState();
            // ClearState drops bindings, not buffer contents. Rebind every draw,
            // but only discard and rewrite when the shader inputs changed.
            let changed = self.uploaded.as_ref() != Some(&constants);
            if changed {
                self.uploaded = None;
                let cb = self.constants[0].as_ref().unwrap();
                super::d3d11::write_cb(c, cb, &constants)
                    .map_err(|e| format!("Map constants: {e}"))?;
                #[cfg(test)]
                {
                    self.constant_writes += 1;
                }
            }
            let measured = if measure
                && !self.histogram_disabled
                && let Some(slot) = free_staging_slot(&self.pending, self.staging.len())
            {
                c.ClearUnorderedAccessViewUint(&self.histogram_view, &[0; 4]);
                c.CSSetShader(&self.compute, None);
                c.CSSetShaderResources(0, Some(&planes));
                c.CSSetConstantBuffers(0, Some(&self.constants));
                let bound = [Some(self.histogram_view.clone())];
                c.CSSetUnorderedAccessViews(0, 1, Some(bound.as_ptr()), None);
                c.Dispatch(picture.size.0.div_ceil(32), picture.size.1.div_ceil(32), 1);
                let unbound: [Option<ID3D11UnorderedAccessView>; 1] = [None];
                c.CSSetUnorderedAccessViews(0, 1, Some(unbound.as_ptr()), None);
                c.CSSetShaderResources(0, Some(&[None, None]));
                c.CopyResource(&self.staging[slot], &self.histogram);
                Some(slot)
            } else {
                None
            };
            c.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: viewport[0],
                TopLeftY: viewport[1],
                Width: viewport[2],
                Height: viewport[3],
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            if let Some([left, top, right, bottom]) = clip {
                c.RSSetState(self.scissored.as_ref());
                c.RSSetScissorRects(Some(&[windows::Win32::Foundation::RECT {
                    left,
                    top,
                    right,
                    bottom,
                }]));
            }
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.VSSetConstantBuffers(0, Some(&self.constants));
            c.PSSetShader(&self.pixel, None);
            c.PSSetShaderResources(0, Some(&planes));
            if mask.is_some() {
                c.PSSetShaderResources(2, Some(&[mask]));
            }
            c.PSSetSamplers(0, Some(&self.sampler));
            c.PSSetConstantBuffers(0, Some(&self.constants));
            if let (Some(moved), Some((shader, inputs))) = (&self.moved, &self.moving) {
                c.PSSetShader(shader, None);
                inputs.bind(c, moved)?;
            }
            c.Draw(3, 0);
            let mut commands = None;
            if let Err(e) = c.FinishCommandList(false, Some(&mut commands)) {
                c.ClearState();
                return Err(format!("FinishCommandList: {e}"));
            }
            let commands = commands.ok_or("no command list")?;
            let context = &self.context;
            let mut executed = false;
            lock(&mut || {
                context.ExecuteCommandList(&commands, true);
                executed = true;
            });
            // A failed bridge wait can skip the closure. A recorded write alone
            // must never let a later command list skip its upload.
            if executed {
                if changed {
                    self.uploaded = Some(constants);
                }
                if let Some(slot) = measured {
                    self.pending.push_back((slot, self.generation));
                }
            }
            Ok(())
        }
    }

    /// The luma of `picture` for frame generation, a slice of its texture. Also makes the shader that
    /// draws the picture moved on: a failure there must not end the direct way of the real ones.
    ///
    /// # Safety
    /// As `draw`.
    pub unsafe fn luma(
        &mut self,
        picture: &Picture,
        lock: &mut dyn FnMut(&mut dyn FnMut()),
    ) -> Result<Source, String> {
        self.make_moving()?;
        // SAFETY: the caller's contract.
        unsafe {
            let [luma, _] = self.views(picture, lock)?;
            Source::new(
                luma.ok_or("the picture has no luma")?,
                true,
                picture.size,
                [1.0, 0.0, 0.0, 0.0],
            )
        }
    }

    /// Makes the shader that draws a predicted picture (`frame_gen_d3d11::draw`).
    fn make_moving(&mut self) -> Result<(), String> {
        if self.moving.is_some() {
            return Ok(());
        }
        // SAFETY: a live device.
        self.moving = Some(unsafe {
            (
                draw::shader(&self.device, &compile_moving()?)?,
                Inputs::new(&self.device)?,
            )
        });
        Ok(())
    }

    /// Makes the rasterizer state that cuts at the scissor rectangle. Everything else in it is as
    /// Direct3D draws without a state.
    fn make_scissored(&mut self) -> Result<(), String> {
        if self.scissored.is_some() {
            return Ok(());
        }
        let state = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_BACK,
            DepthClipEnable: true.into(),
            ScissorEnable: true.into(),
            ..Default::default()
        };
        // SAFETY: a live device and an owned output.
        unsafe {
            self.device
                .CreateRasterizerState(&state, Some(&mut self.scissored))
                .map_err(|e| format!("CreateRasterizerState: {e}"))
        }
    }

    /// Draws `picture` into SDL's back buffer at `destination` (pixels), with `clip` only what is
    /// inside it. Call after SDL's clear and before the overlay.
    ///
    /// # Safety
    /// `renderer` is the live D3D11 renderer of this thread, whose device made this pass.
    #[allow(clippy::too_many_arguments)] // `draw_cut`'s arguments with SDL's renderer as the target
    pub unsafe fn present(
        &mut self,
        renderer: *mut sdl3_sys::everything::SDL_Renderer,
        destination: &sdl3_sys::everything::SDL_FRect,
        picture: &Picture,
        tone: Tone,
        warp: &super::frame_warp::WarpDraw,
        clip: Option<sdl3_sys::everything::SDL_Rect>,
        lock: impl FnMut(&mut dyn FnMut()),
    ) -> Result<(), String> {
        use sdl3_sys::everything::*;
        if crate::render_device::event_pending() {
            return Err("the render device was lost".into());
        }
        let gen_now = super::pipeline::decoder_generation();
        if self.decoder_generation != gen_now {
            self.decoder_generation = gen_now;
            self.views = None;
            self.facts.clear();
        }
        // SAFETY: caller guarantees `renderer` is the live D3D11 renderer on this thread.
        unsafe {
            // Never cache the back-buffer RTV across frames or flushes: DXGI `ResizeBuffers`
            // (which SDL3 may run inside `SDL_PollEvent` on resize, HDR, fullscreen, or DPI
            // transitions, or inside `SDL_FlushRenderer`) fails with `DXGI_ERROR_INVALID_CALL`
            // while any COM reference to buffer 0 survives. Acquire transiently after flush and
            // drop immediately after `draw_warped`.
            if !SDL_FlushRenderer(renderer) {
                return Err(format!("SDL_FlushRenderer: {}", crate::sdl::error()));
            }
            let properties = SDL_GetRendererProperties(renderer);
            let swapchain_raw = SDL_GetPointerProperty(
                properties,
                SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
                std::ptr::null_mut(),
            );
            let swapchain =
                windows::Win32::Graphics::Dxgi::IDXGISwapChain::from_raw_borrowed(&swapchain_raw)
                    .ok_or("the renderer has no swap chain")?;
            let buffer = swapchain
                .GetBuffer::<ID3D11Texture2D>(0)
                .map_err(|e| format!("the back buffer: {e}"))?;
            let mut target = None;
            self.device
                .CreateRenderTargetView(&buffer, None, Some(&mut target))
                .map_err(|e| format!("the back buffer's view: {e}"))?;
            drop(buffer);
            let target = target.ok_or("no back buffer view")?;
            let mut scale = 1.0;
            SDL_GetRenderColorScale(renderer, &mut scale);
            let linear = SDL_GetNumberProperty(
                properties,
                SDL_PROP_RENDERER_OUTPUT_COLORSPACE_NUMBER,
                i64::from(SDL_COLORSPACE_SRGB.0),
            ) == i64::from(SDL_COLORSPACE_SRGB_LINEAR.0);
            let output = Output {
                linear,
                dither_8bit: !linear && picture.ten_bit,
                color_scale: scale
                    * SDL_GetFloatProperty(
                        properties,
                        SDL_PROP_RENDERER_SDR_WHITE_POINT_FLOAT,
                        1.0,
                    ),
                headroom: SDL_GetFloatProperty(
                    properties,
                    SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT,
                    1.0,
                ),
            };
            let viewport = [destination.x, destination.y, destination.w, destination.h];
            let clip = clip.map(|c| [c.x, c.y, c.x + c.w, c.y + c.h]);
            self.draw_cut(&target, viewport, picture, output, tone, warp, clip, lock)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The constants fill the shader's `Draw` block, Frame Warp's rows last.
    #[test]
    fn the_constants_end_with_frame_warps_rows() {
        assert_eq!(std::mem::size_of::<Constants>(), 96);
        assert_eq!(std::mem::offset_of!(Constants, warp), 48);
        assert_eq!(std::mem::offset_of!(Constants, warp_lens), 64);
        assert_eq!(std::mem::offset_of!(Constants, warp_v2), 80);
        let shader = include_str!("../direct.hlsl");
        let gamma = shader.find("float hlgGamma;").expect("the HLG row");
        let warp = shader.find("float4 warp;").expect("the warp row");
        assert!(
            gamma < warp && !shader[gamma + "float hlgGamma;".len()..warp].contains(';'),
            "the warp row follows the HLG row"
        );
        assert!(
            crate::stream::frame_warp_v2::rows_end_block(&shader[warp..]),
            "the lens row and Frame Warp 2's row follow it and end the block"
        );
        assert!(shader.contains("Texture2D<float> hudMask : register(t2);"));
    }

    #[test]
    fn sdr_path_clamps_rgb_before_scrgb_linearization() {
        let shader = include_str!("../direct.hlsl");
        let sdr = shader.find("} else {").expect("SDR else branch");
        let sat = shader[sdr..]
            .find("rgb = saturate(rgb);")
            .expect("SDR saturate clamp");
        let lin = shader[sdr..]
            .find("srgbToLinear(rgb.r)")
            .expect("scRGB srgbToLinear");
        assert!(
            sat < lin,
            "SDR must clamp superwhites/undershoot before srgbToLinear on RGBA16F"
        );
    }

    #[test]
    fn the_switches_follow_v_plus() {
        assert!(
            pass_wanted(None)
                && pass_wanted(Some("1"))
                && !pass_wanted(Some("0"))
                && !pass_wanted(Some(" 0 "))
        );
        // Nightjar #112: Intel UHD Graphics removed the device with the decoder's textures bound,
        // so every vendor copies unless told to bind.
        assert!(!binds(0x8086, true, None), "copies on Intel too");
        assert!(
            !binds(0x1002, true, None) && !binds(0x10de, true, None),
            "and on AMD and NVIDIA"
        );
        assert!(
            binds(0x8086, true, Some("1")) && binds(0x10de, true, Some("1")),
            "unless told"
        );
        assert!(!binds(0x8086, true, Some("0")) && !binds(0x10de, true, Some("0")));
        assert!(
            !binds(0x8086, false, Some("1")),
            "without the pass nothing reads the decoder's textures"
        );
    }

    #[test]
    fn histogram_measuring_stops_after_repeated_failures_and_reports_once() {
        let (mut failures, mut disabled) = (0u32, false);
        for _ in 1..HISTOGRAM_FAILURE_LIMIT {
            assert!(
                !note_histogram_failure(&mut failures, &mut disabled),
                "not yet"
            );
            assert!(!disabled);
        }
        assert_eq!(failures, HISTOGRAM_FAILURE_LIMIT - 1);
        failures = 0; // a success in between starts the count over
        for _ in 1..HISTOGRAM_FAILURE_LIMIT {
            assert!(!note_histogram_failure(&mut failures, &mut disabled));
        }
        assert!(
            note_histogram_failure(&mut failures, &mut disabled),
            "the tripping failure"
        );
        assert!(disabled);
        assert!(
            !note_histogram_failure(&mut failures, &mut disabled),
            "reported once only"
        );
    }

    #[test]
    fn hlg_follows_bt2100() {
        // The 1000-nit reference display: gamma 1.2, 75% HLG (reference white) at 203 nits
        // (BT.2408), full code at the peak, black at 0.
        let reference = hlg_display(1.0, 80.0);
        assert_eq!(
            reference,
            HlgDisplay {
                peak: 1000.0,
                gamma: 1.2,
                white: 203.0
            },
            "an SDR output"
        );
        let white = hlg_nits([0.75; 3], reference);
        assert!(white.iter().all(|n| (n - 203.0).abs() < 1.5), "{white:?}");
        assert!(
            hlg_nits([1.0; 3], reference)
                .iter()
                .all(|n| (n - 1000.0).abs() < 0.1)
        );
        assert_eq!(hlg_nits([0.0; 3], reference), [0.0; 3]);
        // The lower half is the square-root part: 0.5 is a twelfth of scene white.
        let half = hlg_nits(
            [0.5; 3],
            HlgDisplay {
                peak: 1000.0,
                gamma: 1.0,
                white: 203.0,
            },
        );
        assert!((half[0] - 1000.0 / 12.0).abs() < 1e-6, "{half:?}");
        // An HDR display with 4x headroom over a 200-nit SDR white: rendered for its 800 nits.
        let hdr = hlg_display(4.0, 200.0);
        assert_eq!((hdr.peak, hdr.white), (800.0, 200.0));
        assert!((hdr.gamma - (1.2 + 0.42 * 0.8f32.log10())).abs() < 1e-6);
        assert!(
            hlg_nits([1.0; 3], hdr)
                .iter()
                .all(|n| (n - 800.0).abs() < 0.1),
            "full code lands on the display's peak"
        );
        assert_eq!(
            tonemap_factors(hdr.peak, hdr.white, 4.0),
            None,
            "so it needs no tone map"
        );
        // A dim display does not get a gamma below 1; a broken headroom is the reference display.
        assert_eq!(hlg_display(1.5, 100.0).gamma, 1.0);
        assert_eq!(hlg_display(f32::INFINITY, 200.0).peak, 1000.0);
        // The OOTF keeps the colour's ratios: a red is as red as it was in scene light.
        let red = hlg_nits([0.9, 0.3, 0.3], reference);
        assert!(red[0] > 5.0 * red[1] && (red[1] - red[2]).abs() < 1e-9);
    }

    #[test]
    fn transfers_set_their_own_shader_flags() {
        let picture = |transfer| Picture {
            texture: std::ptr::null_mut(),
            slice: 0,
            size: (1, 1),
            ten_bit: true,
            full_range: false,
            matrix: 2,
            transfer,
            centred_chroma: false,
        };
        let output = Output {
            linear: true,
            dither_8bit: true,
            color_scale: 1.0,
            headroom: 4.0,
        };
        assert_eq!(
            flags(&picture(Transfer::Pq), &output, false) & (1 << 4 | 1 << 7),
            1 << 4
        );
        assert_eq!(
            flags(&picture(Transfer::Hlg), &output, false) & (1 << 4 | 1 << 7),
            1 << 7,
            "HLG is never drawn as PQ"
        );
        assert_eq!(
            flags(&picture(Transfer::Sdr), &output, false) & (1 << 4 | 1 << 7),
            0
        );
        assert_eq!(
            flags(&picture(Transfer::Sdr), &output, false) & (1 << 9),
            0,
            "linear scRGB never enables 8-bit dither"
        );
        let srgb_dither = Output {
            linear: false,
            dither_8bit: true,
            color_scale: 1.0,
            headroom: 1.0,
        };
        assert_eq!(
            flags(&picture(Transfer::Sdr), &srgb_dither, false) & (1 << 9),
            1 << 9,
            "8-bit sRGB target enables ordered dither flag"
        );
    }

    #[test]
    fn the_tone_map_is_sdls() {
        // SDL: factor1 = output / input², factor2 = 1 / output, only when the input exceeds the output.
        let (a, b) = tonemap_factors(1000.0, 200.0, 2.5).unwrap();
        assert!((a - 2.5 / 25.0).abs() < 1e-6 && (b - 0.4).abs() < 1e-6);
        assert_eq!(tonemap_factors(400.0, 200.0, 2.5), None);
        assert_eq!(tonemap_factors(1000.0, 200.0, 0.0), None);
        // The content peak lands on the display's peak.
        let peak = 5.0f32;
        assert!((peak * (1.0 + a * peak) / (1.0 + b * peak) - 2.5).abs() < 1e-5);
    }

    #[test]
    fn the_histogram_peak_ignores_a_few_stray_pixels() {
        assert_eq!(histogram_peak(&[0; BINS]), None);
        let mut counts = [0u32; BINS];
        counts[100] = 1_000_000;
        counts[250] = 10;
        let peak = histogram_peak(&counts).unwrap();
        assert!(
            (f64::from(peak) - pq_nits(101.0 / 256.0)).abs() < 1e-3,
            "{peak}"
        );
        counts[250] = 1000;
        assert!(
            histogram_peak(&counts).unwrap() > 5000.0,
            "1 in 1000 is too many to ignore"
        );
        assert!((pq_nits(0.508) - 100.0).abs() < 1.0 && (pq_nits(0.7518) - 1000.0).abs() < 5.0);
    }

    #[test]
    fn the_measured_peak_drifts_within_a_scene_and_jumps_at_a_cut() {
        let mut tracker = PeakTracker::default();
        assert_eq!(tracker.update(1000.0), 1000.0);
        let drift = tracker.update(1100.0);
        assert!(
            (drift - 1005.0).abs() < 0.01,
            "0.4 dB moves a twentieth: {drift}"
        );
        assert_eq!(tracker.update(4000.0), 4000.0, "6 dB is a new scene");
        let between = PeakTracker {
            smoothed: Some(1000.0),
        }
        .clone_update(1585.0);
        assert!(
            between > 1100.0 && between < 1585.0,
            "2 dB moves part of the way: {between}"
        );
    }

    impl PeakTracker {
        fn clone_update(mut self, measured: f32) -> f32 {
            self.update(measured)
        }
    }

    #[test]
    fn direct_clears_cached_views_and_facts_on_decoder_generation_or_bridge_bump() {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};

        // SAFETY: Plain D3D11 WARP calls on this thread.
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .unwrap();
            let device = device.unwrap();
            let mut pass = Direct::new(&device).unwrap();

            let mut tex = None;
            device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 16,
                        Height: 16,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_NV12,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut tex),
                )
                .unwrap();
            let tex = tex.unwrap();

            // Populate both `facts` and `views` caches.
            let _ = pass.facts.of(&tex);
            pass.views = Some((
                false,
                vec![(tex.as_raw() as usize, tex.clone(), Default::default())],
            ));
            assert_eq!(pass.facts.queries, 1);
            assert!(pass.views.is_some());

            // Same generation & bridge id keeps caches warm (no re-query).
            let gen0 = pass.decoder_generation;
            pass.sync_decoder_generation(gen0, None);
            let _ = pass.facts.of(&tex);
            assert_eq!(
                pass.facts.queries, 1,
                "unchanged generation keeps facts cached"
            );
            assert!(pass.views.is_some());

            // Advancing decoder_generation clears both `views` and `facts`.
            pass.sync_decoder_generation(gen0 + 1, None);
            assert!(
                pass.views.is_none(),
                "decoder generation bump clears cached views"
            );
            let _ = pass.facts.of(&tex);
            assert_eq!(
                pass.facts.queries, 2,
                "decoder generation bump clears cached facts"
            );

            // Changing DecodeBridge id clears both `views` and `facts` too.
            pass.views = Some((
                false,
                vec![(tex.as_raw() as usize, tex.clone(), Default::default())],
            ));
            pass.sync_decoder_generation(gen0 + 1, Some(42));
            assert!(pass.views.is_none(), "bridge id change clears cached views");
            let _ = pass.facts.of(&tex);
            assert_eq!(
                pass.facts.queries, 3,
                "bridge id change clears cached facts"
            );
        }
    }

    #[test]
    fn direct_draw_reuses_only_submitted_constants_and_releases_the_back_buffer() {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};

        // SAFETY: Plain D3D11 WARP calls on this thread.
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .unwrap();
            let device = device.unwrap();
            let mut pass = Direct::new(&device).unwrap();

            let mut src = None;
            device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 16,
                        Height: 16,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_NV12,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut src),
                )
                .unwrap();
            let src = src.unwrap();

            let mut back_buffer = None;
            device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 16,
                        Height: 16,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut back_buffer),
                )
                .unwrap();
            let back_buffer = back_buffer.unwrap();

            let mut rtv = None;
            device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut rtv))
                .unwrap();
            let rtv = rtv.unwrap();

            let picture = Picture {
                texture: src.as_raw(),
                slice: 0,
                size: (16, 16),
                ten_bit: false,
                full_range: false,
                matrix: 0,
                transfer: Transfer::Sdr,
                centred_chroma: false,
            };
            let output = Output {
                linear: true,
                dither_8bit: false,
                color_scale: 1.0,
                headroom: 1.0,
            };
            let viewport = [0.0, 0.0, 16.0, 16.0];
            for _ in 0..2 {
                pass.draw(&rtv, viewport, &picture, output, Tone::default(), |f| f())
                    .unwrap();
            }
            assert_eq!(pass.constant_writes, 1, "same inputs only need one map");

            let brighter = Output {
                color_scale: 2.0,
                ..output
            };
            pass.draw(&rtv, viewport, &picture, brighter, Tone::default(), |_| {})
                .unwrap();
            assert!(
                pass.uploaded.is_none(),
                "a skipped submission never commits its constants"
            );
            pass.draw(&rtv, viewport, &picture, brighter, Tone::default(), |f| f())
                .unwrap();
            assert_eq!(pass.constant_writes, 3, "retry the unexecuted write");
            assert_eq!(pass.uploaded.unwrap().color_scale, 2.0);
            pass.reset();
            pass.draw(&rtv, viewport, &picture, brighter, Tone::default(), |f| f())
                .unwrap();
            assert_eq!(
                pass.constant_writes, 4,
                "a new stream starts with a fresh upload"
            );
            drop(rtv);
            pass.context.Flush();

            // Check COM refcount on `back_buffer` via AddRef/Release: only our local handle
            // should remain (refcount == 1) so DXGI `ResizeBuffers` can never fail.
            let unk: windows::core::IUnknown = back_buffer.cast().unwrap();
            let refs_after_add = (unk.vtable().AddRef)(unk.as_raw());
            let refs_after_release = (unk.vtable().Release)(unk.as_raw());
            drop(unk);
            assert_eq!(
                refs_after_add, 3,
                "local back_buffer + unk + temporary AddRef"
            );
            assert_eq!(
                refs_after_release, 2,
                "Direct must not retain any COM reference to the render target after draw()"
            );
        }
    }
}

#[cfg(test)]
mod gpu_tests;
