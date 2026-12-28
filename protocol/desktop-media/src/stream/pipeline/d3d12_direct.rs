//! Native D3D12VA (H.264/HEVC/AV1) pipeline driver (only when native decoders are
//! enabled — the `native_decoding` setting, with `NIGHTJAR_NATIVE_DECODER` overriding;
//! Windows): the synchronous counterpart of `vk_direct` — access units go through Phase
//! 1's parser into the Phase 3 `d3d12_decode` session, and each decoded picture is queued
//! as [`Picture::D3d12Video`] with its output lease. The session opens lazily on the
//! first parseable access unit (the SPS/PPS it needs live there, as the VT session's
//! do), and every failure — parse, open, decode, stall — is an `Err` the caller turns
//! into the sticky FFmpeg fallback, never a silent decoder switch. The one failure
//! that does not fall back is a parameter-set change (the `SessionSizing` check for
//! H.264, the params-identity checks for HEVC/AV1) on a keyframe access unit: the
//! session and parser state are dropped and rebuilt fresh, and the same access unit
//! is retried exactly once on the new session (see `submit_frame`); a retry failure,
//! or a parameter change on a non-keyframe, keeps the sticky fallback.
//!
//! The rung opens only when the presenter can show the session's pictures: the session
//! decodes on a D3D12 device created on the presenter (D3D11) device's own DXGI adapter
//! (`Session::open_on_device`), and the presenter waits the lease's fence, opens the
//! leased resource's shared handle as an `ID3D11Texture2D` on that presenter device and
//! copies slice 0 into the video texture (`upload_d3d12`). Both halves exist on Windows;
//! elsewhere this module is not compiled and no GPU decode runs.
//!
//! Depths: H.264 is 8-bit 4:2:0 only; HEVC and AV1 admit 8-bit (NV12) and 10-bit
//! (P010) 4:2:0, both presented by `upload_d3d12` as matched format pairs, plus
//! packed 4:4:4 (AYUV/Y410) when the stream negotiates packed chroma — unpacked
//! planar 4:4:4 stays refused (there is no such surface format) (12-bit refuses at
//! session open, taking the sticky FFmpeg fallback — never a downconvert).
//! AV1 additionally refuses its unrepresentable shapes visibly in `d3d12_decode`
//! (show-existing, film grain, frame ids). HEVC pictures with `pic_output_flag` clear
//! are decoded and kept as references but never queued, exactly like the Vulkan rung.
//!
//! Once this native rung is selected, prepare the adapter device and command queues
//! while waiting for the first access unit. Codec-specific objects still open lazily.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use windows::Win32::Graphics::{Direct3D12::ID3D12Device, Dxgi::IDXGIAdapter};

use nightjar_core::session::{self, DecodeStatus, VideoSetup};
use nightjar_core::video::Frame;

use super::chip_time::ChipClock;
#[cfg(test)]
use super::native_check;
use super::native_common::{
    AllCodecParsers, Losses, ParseErrorCtx, Parsed, arm_stall_since, check_stall_unless_waiting,
    finish_rebuild, frame_pts, handle_parse_error, meta_color_range_for, meta_color_space_for,
    meta_color_trc, native_codec_of, parsed_centred_chroma, parsed_display_size,
    parsed_is_keyframe, parsed_sei, parsed_transfer_characteristics, record_decode_window,
    record_pipeline_full_drop, resolve_picture_geometry, starts_with_keyframe,
    sync_confirmed_decoded,
};
use super::{Decoded, Shared};
use crate::media::{D3d12Meta, HELD_BEYOND_WAITING, Picture};
use crate::native_decode::Codec;
use crate::native_decode::d3d12_decode::{
    D3d12DecodeError, MAX_TRANSIENT_OUTPUTS, OutputLease, Session, SessionDevice,
};

const LABEL: &str = "native D3D12VA";

/// Whether the presenter can show native D3D12VA pictures: `upload_d3d12` in the
/// presenter waits the lease's fence, opens its shared handle on the presenter D3D11
/// device and copies slice 0 into the video texture. That branch exists on Windows
/// (this module's only platform), so — mirroring `vk_direct::presenter_wired` — the
/// rung is wired exactly where the presenting entry is.
pub(super) fn d3d12_presenter_wired() -> bool {
    const UPLOAD_D3D12_WIRED: bool = true;
    cfg!(windows) && UPLOAD_D3D12_WIRED
}

/// The presenter accepts unpacked 4:2:0 or packed AYUV/Y410. Only HEVC and
/// AV1 support packed output or 10-bit depth.
fn shape_eligible(codec: Codec, ten_bit: bool, chroma444: bool, chroma_packing: u8) -> bool {
    let packed444 = chroma444 && chroma_packing == 1 && matches!(codec, Codec::Hevc | Codec::Av1);
    matches!(codec, Codec::H264 | Codec::Hevc | Codec::Av1)
        && (!ten_bit || matches!(codec, Codec::Hevc | Codec::Av1))
        && ((!chroma444 && chroma_packing == 0) || packed444)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rung_eligible(
    native_on: bool,
    codec: Codec,
    ten_bit: bool,
    chroma444: bool,
    chroma_packing: u8,
    refused: bool,
    presenter_ready: bool,
) -> bool {
    native_on
        && shape_eligible(codec, ten_bit, chroma444, chroma_packing)
        && !refused
        && presenter_ready
}

/// Read back test clips on adapter zero for hardware conformance checks.
#[cfg(test)]
fn decode_clips(
    codec: Codec,
) -> impl FnMut(&crate::mp4::Clip, usize) -> Result<Vec<Vec<u8>>, String> + Send + 'static {
    move |clip, pictures| {
        let mut parsers = AllCodecParsers::new();
        let mut session: Option<Session> = None;
        let mut frames = Vec::new();
        for au in clip.samples.iter().take(pictures) {
            let parsed_pictures = parsers
                .parse_access_unit(codec, au)
                .map_err(|error| format!("parsing: {error}"))?;
            for parsed in &parsed_pictures {
                if session.is_none() {
                    let opened = match parsed {
                        Parsed::H264(info) => Session::open(&info.params),
                        Parsed::Hevc(info) => Session::open_hevc(&info.params),
                        Parsed::Av1(info) => Session::open_av1(&info.params),
                    };
                    session = Some(
                        opened
                            .map_err(|error| format!("native D3D12VA session refused: {error}"))?,
                    );
                }
                let current = session.as_mut().expect("opened above");
                let lease =
                    decode_d3d12_picture(current, au, parsed).map_err(|failure| match failure {
                        DecodeFail::Fatal(why)
                        | DecodeFail::ParameterChange(why)
                        | DecodeFail::StaleDpb { why, .. } => why,
                        DecodeFail::Full => "output ring full".into(),
                        DecodeFail::NeedIdr => "session waits for a key frame".into(),
                    })?;
                let Some(lease) = lease else {
                    continue;
                };
                current
                    .wait(lease.fence_value())
                    .map_err(|error| error.to_string())?;
                let planes =
                    crate::native_decode::d3d12_decode::read_planes(current, lease.resource())
                        .map_err(|error| error.to_string())?;
                if planes.len() < 2 {
                    return Err("the picture has no NV12 planes".into());
                }
                let (width, height) = (usize::from(clip.width), usize::from(clip.height));
                let (coded_w, coded_h) = (lease.width() as usize, lease.height() as usize);
                let luma_stride = planes[0].len() / coded_h.max(1);
                let chroma_stride = planes[1].len() / (coded_h / 2).max(1);
                if width > coded_w || height > coded_h {
                    return Err(format!(
                        "picture {coded_w}x{coded_h} is smaller than {width}x{height}"
                    ));
                }
                let mut nv12 = Vec::with_capacity(width * height * 3 / 2);
                for y in 0..height {
                    let start = y * luma_stride;
                    let row = planes[0]
                        .get(start..start + width)
                        .ok_or("luma plane is too small")?;
                    nv12.extend_from_slice(row);
                }
                for y in 0..height / 2 {
                    let start = y * chroma_stride;
                    let row = planes[1]
                        .get(start..start + width)
                        .ok_or("chroma plane is too small")?;
                    nv12.extend_from_slice(row);
                }
                frames.push(nv12);
            }
        }
        Ok(frames)
    }
}

/// How many pictures may wait for the presenter: what the pacer and the queue can hold
/// ([`super::pool_waiting`]), within the outputs one session makes.
fn output_waiting(host_times: bool, queue_limit: usize, fps: i32) -> usize {
    super::pool_waiting(host_times, queue_limit, fps.max(1) as u32)
        .min(MAX_TRANSIENT_OUTPUTS - HELD_BEYOND_WAITING - 1)
}

/// The `D3d12Meta.format_name` for a picture's leased-resource format: the packed
/// 4:4:4 formats by depth, else the 4:2:0 pair. Pure, so the meta/lease pairing the
/// presenter checks is testable without a session.
fn d3d12_meta_format_name(chroma444: bool, ten_bit: bool) -> &'static str {
    match (chroma444, ten_bit) {
        (true, true) => "y410",
        (true, false) => "ayuv",
        (false, true) => "p010",
        (false, false) => "nv12",
    }
}

/// Obtain an owned reference to the presenter's adapter for same-adapter sharing.
///
/// # Safety
/// `raw` must be the presenting thread's live `ID3D11Device` (the pipeline's
/// `Hardware::D3d11` device), kept alive by the renderer for the stream's life.
unsafe fn presenter_adapter(raw: *mut c_void) -> Result<IDXGIAdapter, String> {
    use windows::Win32::Graphics::{Direct3D11::ID3D11Device, Dxgi::IDXGIDevice};
    use windows::core::Interface;

    // SAFETY: Caller guarantees `raw` is the renderer's live D3D11 device.
    unsafe {
        let presenter = ID3D11Device::from_raw_borrowed(&raw)
            .ok_or("the presenter has no Direct3D 11 device to decode beside")?;
        let dxgi: IDXGIDevice = presenter
            .cast()
            .map_err(|e| format!("querying IDXGIDevice on the presenter device: {e}"))?;
        let adapter: IDXGIAdapter = dxgi
            .GetAdapter()
            .map_err(|e| format!("reading the presenter device's DXGI adapter: {e}"))?;
        Ok(adapter)
    }
}

fn create_device(adapter: IDXGIAdapter) -> Result<ID3D12Device, String> {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::D3D12CreateDevice;
    use windows::core::{IUnknown, Interface};
    let adapter_unknown: IUnknown = adapter
        .cast()
        .map_err(|e| format!("querying IUnknown on the presenter adapter: {e}"))?;
    // SAFETY: the owned adapter and output live through the call.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter_unknown, D3D_FEATURE_LEVEL_11_0, &mut device)
            .map_err(|e| format!("creating a D3D12 device on the presenter adapter: {e}"))?;
        device.ok_or_else(|| "D3D12CreateDevice returned no device".to_owned())
    }
}

/// Live native D3D12VA decoder state owned by [`super::Decoder`]. The first access unit
/// that parses opens the session; until then non-IDR pictures are dropped asking for a
/// key frame, as the VT/Vulkan drivers' session-less states do.
pub(super) struct D3d12Direct {
    setup: VideoSetup,
    shared: Arc<Shared>,
    /// The presenter's D3D11 device (the pipeline's `Hardware::D3d11` device) to decode
    /// beside, as a raw address so this state stays `Send` like the decoder it rides on;
    /// 0 when the renderer has none, which refuses the rung at the first frame.
    d3d11: usize,
    /// Overlap device creation with network startup. Only the owned DXGI adapter
    /// crosses threads, so cancellation never leaves a borrowed presenter behind.
    pending_device: Option<Preparation>,
    codec: Codec,
    parsers: AllCodecParsers,
    session: Option<Session>,
    /// This session's confirmed-decode count already synced into
    /// `shared.counters.decoded` (stall accounting keys off GPU confirmation,
    /// never submit returns, under async submission).
    applied_confirmed: u64,
    stall_since_us: Option<u64>,
    said_full: bool,
    /// An unrecoverable `PipelineFull` dropped a frame: non-keyframes skip
    /// cleanly with `DecodeStatus::NeedIdr` until a keyframe clears the poison.
    awaiting_idr: bool,
    losses: Losses,
    /// In-rung session rebuilds this stream (parameter change on a keyframe):
    /// counted for the log line, deliberately uncapped — see
    /// `pipeline::rebuild_decision`.
    rebuilds: u64,
    /// Waits for the chip to end the pictures.
    chip: ChipClock,
    /// Pictures that may wait for the presenter, as for FFmpeg's pool ([`output_waiting`]).
    waiting: usize,
    // Validate every shape before submitting the first picture of this AU.
    shapes: Vec<(u32, u32, bool, bool)>,
}

type Preparation = std::thread::JoinHandle<Result<SessionDevice, String>>;

fn finish_preparation(worker: Preparation) -> Option<SessionDevice> {
    let reason = match worker.join() {
        Ok(Ok(ready)) if ready.is_lost() => "the graphics driver was reset since".to_owned(),
        Ok(Ok(ready)) => return Some(ready),
        Ok(Err(message)) => message,
        Err(_) => "device worker panicked".to_owned(),
    };
    eprintln!("nightjar: D3D12 preparation failed ({reason}), retrying on the decode thread");
    None
}

impl D3d12Direct {
    pub(super) fn new(setup: VideoSetup, shared: Arc<Shared>, d3d11: *mut c_void) -> Self {
        let codec = native_codec_of(&setup);
        let waiting = output_waiting(
            shared.host_times.load(Ordering::Relaxed),
            shared.queue_limit,
            setup.fps,
        );
        let pending_device = if !d3d11.is_null() {
            // SAFETY: the renderer keeps its device alive for the stream.
            unsafe { presenter_adapter(d3d11) }
                .ok()
                .and_then(|adapter| {
                    std::thread::Builder::new()
                        .name("nightjar-d3d12".into())
                        .spawn(move || create_device(adapter).map(SessionDevice::prepare))
                        .ok()
                })
        } else {
            None
        };
        Self {
            pending_device,
            setup,
            shared,
            d3d11: d3d11 as usize,
            codec,
            parsers: AllCodecParsers::new(),
            session: None,
            applied_confirmed: 0,
            stall_since_us: None,
            said_full: false,
            awaiting_idr: false,
            losses: Losses::default(),
            rebuilds: 0,
            chip: ChipClock::default(),
            waiting,
            shapes: Vec::new(),
        }
    }

    /// Drops the session and the active codec's parser state for an in-rung
    /// rebuild: the next parse of the same (keyframe) access unit re-seeds the
    /// parser from the parameter sets it carries, and the session reopens
    /// lazily on that AU (a fresh session also clears any `PipelineFull`
    /// poison). The stall clock restarts with the new session (the
    /// session-open arm in `submit_frame`), the confirmed-count sync restarts
    /// at the new session's zero, and the shared counters keep running — the
    /// stream was never refused, so no `d3d12_refused` state is touched here.
    fn reset_for_rebuild(&mut self) {
        self.session = None;
        self.parsers.reset(self.codec);
        self.applied_confirmed = 0;
        self.awaiting_idr = false;
        finish_rebuild(
            &mut self.stall_since_us,
            &mut self.said_full,
            &mut self.rebuilds,
        );
    }

    /// Submits one access unit. `Err(reason)` means the native path cannot run for this
    /// stream and the caller falls back to FFmpeg stickily; a picture whose output ring stays
    /// full after queue eviction is counted replaced and requests an IDR (`Ok(NeedIdr)`),
    /// skipping non-keyframes until a recovery keyframe arrives.
    pub(super) fn submit_frame(&mut self, frame: &Frame) -> Result<DecodeStatus, String> {
        let now_us = session::now_us();
        // Stall accounting keys off GPU-confirmed decodes, never submit
        // returns: sync this session's confirmed count into the shared
        // `decoded` counter first (a confirmation clears the stall clock; a
        // submit that merely queued does not).
        if let Some(session) = self.session.as_mut() {
            sync_confirmed_decoded(
                &mut self.applied_confirmed,
                session.confirmed_decoded(),
                &self.shared,
                &mut self.stall_since_us,
            );
        }
        let waiting = self.awaiting_idr || self.session.as_ref().is_none_or(Session::is_poisoned);
        check_stall_unless_waiting(waiting, self.stall_since_us, now_us, LABEL)?;

        let started = session::now_us();
        // Parse -> open -> decode, retried exactly once after an in-rung rebuild
        // (`rebuilt`): a parameter-set change on a keyframe drops the session and
        // parser state and re-runs this body on the same access unit, whose
        // parameter sets re-seed the fresh parser and open the fresh session.
        // Every other outcome leaves this loop exactly as before.
        let mut rebuilt = false;
        // An AV1 access unit may carry several pictures (hidden reference
        // frames plus show-existing presentations, in decode order): AV1
        // parses to a picture list and every picture is decoded in turn
        // below, queueing only the shown ones (the session returns `None`
        // for hidden frames). H.264/HEVC carry one picture per AU, as before.
        'attempt: loop {
            let pictures = match self.parsers.parse_access_unit(self.codec, frame.data()) {
                Ok(pictures) => pictures,
                Err(error) => {
                    return handle_parse_error(
                        &self.shared,
                        ParseErrorCtx {
                            waiting_for_idr: waiting,
                            rebuilt,
                            frame_type: frame.frame_type,
                            backend_label: "native D3D12VA",
                            codec: self.codec,
                        },
                        error,
                    );
                }
            };
            if self.awaiting_idr && !starts_with_keyframe(&pictures, frame.frame_type) {
                return Ok(DecodeStatus::NeedIdr);
            }
            // Shape gate per picture: 4:2:0, or packed 4:4:4 on the packed rung,
            // with a session-presented depth. H.264 is 8-bit 4:2:0 only (a 10-bit
            // or 4:4:4 H.264 AU refuses here); HEVC/AV1 admit 8 and 10 bits here
            // and let the session open refuse 12-bit visibly (sticky FFmpeg
            // fallback, never a downconvert). Every picture's shape is validated
            // before any of them is decoded, so a refused shape cannot leave an
            // earlier picture of the same AU already queued. (`display_*,
            // ten_bit, chroma444` below are per-picture; `ten_bit` is truthful from
            // the parsed depth — exactly 10 bits — and both ride `D3d12Meta`.)
            self.shapes.clear();
            for shape_parsed in &pictures {
                let (display_w, display_h) = parsed_display_size(shape_parsed);
                let (supported_shape, ten_bit, chroma444) = match shape_parsed {
                    Parsed::H264(info) => (
                        info.params.chroma_format_idc == 1
                            && info.params.bit_depth_luma == 8
                            && info.params.bit_depth_chroma == 8,
                        info.params.bit_depth_luma == 10,
                        false,
                    ),
                    Parsed::Hevc(info) => (
                        matches!(info.params.chroma_format_idc, 1 | 3)
                            && !info.params.separate_colour_plane_flag
                            && info.params.bit_depth_luma_minus8
                                == info.params.bit_depth_chroma_minus8,
                        info.params.bit_depth_luma_minus8 == 2,
                        info.params.chroma_format_idc == 3,
                    ),
                    Parsed::Av1(info) => (
                        !info.params.mono_chrome
                            && ((info.params.chroma_subsampling_x
                                && info.params.chroma_subsampling_y)
                                || (info.params.seq_profile == 1
                                    && !info.params.chroma_subsampling_x
                                    && !info.params.chroma_subsampling_y)),
                        info.params.bit_depth == 10,
                        info.params.seq_profile == 1
                            && !info.params.chroma_subsampling_x
                            && !info.params.chroma_subsampling_y,
                    ),
                };
                if !supported_shape {
                    self.shared
                        .counters
                        .decode_errors
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(match self.codec {
                        Codec::Hevc => "native D3D12VA only decodes 4:2:0 or packed 4:4:4 \
                         HEVC with equal luma/chroma depths this wave (12-bit refuses at \
                         session open; mono/4:2:2/other chroma is refused here, not copied)"
                            .to_owned(),
                        Codec::Av1 => "native D3D12VA only decodes 4:2:0 or packed 4:4:4 \
                         AV1 this wave (12-bit refuses at session open; mono/4:2:2/other \
                         chroma is refused here, not copied)"
                            .to_owned(),
                        _ => "native D3D12VA only decodes 8-bit 4:2:0 H.264".to_owned(),
                    });
                }
                self.shapes.push((display_w, display_h, ten_bit, chroma444));
            }
            // Whether any picture of this AU was already submitted in this
            // attempt: a parameter-change rebuild below re-parses and
            // re-decodes the whole AU, so it is only sound before the first
            // submit (see the `ParameterChange` arm).
            let mut submitted_any = false;
            // The end of the last picture of the AU is the AU's.
            let mut last_end = None;
            for (index, parsed) in pictures.iter().enumerate() {
                let (display_w, display_h, ten_bit, chroma444) = self.shapes[index];
                let sei = parsed_sei(parsed);
                // The picture's parsed transfer rides its `D3d12Meta`
                // (`meta_color_trc`): 18 for HLG, which the presenter draws
                // as HLG on the copied texture — accepted on every access
                // unit, including a mid-stream colour-description switch,
                // never refused here.
                let transfer = parsed_transfer_characteristics(parsed);

                if self.session.is_none() {
                    // The session decodes beside the presenter device, so the presenter can open
                    // its pictures' shared handles on that device; without that device there is
                    // nothing to present on, and the rung refuses visibly (sticky FFmpeg fallback).
                    if self.d3d11 == 0 {
                        return Err(
                            "native D3D12VA needs the presenter's Direct3D 11 device, which this \
                     renderer does not have"
                                .into(),
                        );
                    }
                    let device = match self.pending_device.take().and_then(finish_preparation) {
                        Some(ready) => ready,
                        None => {
                            // SAFETY: the renderer keeps its device alive for the stream.
                            unsafe { presenter_adapter(self.d3d11 as *mut c_void) }
                                .and_then(create_device)
                                .map(SessionDevice::from)
                                .map_err(|error| {
                                    format!("native D3D12VA session refused: {error}")
                                })?
                        }
                    };
                    let (session, label) = match (&self.codec, parsed) {
                        (Codec::H264, Parsed::H264(info)) => (
                            Session::open_on_device(device, &info.params),
                            "h264 d3d12va (direct)",
                        ),
                        (Codec::Hevc, Parsed::Hevc(info)) => (
                            Session::open_on_device_hevc(device, &info.params),
                            "hevc d3d12va (direct)",
                        ),
                        (Codec::Av1, Parsed::Av1(info)) => (
                            Session::open_on_device_av1(device, &info.params),
                            "av1 d3d12va (direct)",
                        ),
                        _ => return Err("native D3D12VA parsed codec mismatch".to_owned()),
                    };
                    let mut session = session
                        .map_err(|error| format!("native D3D12VA session refused: {error}"))?;
                    {
                        use windows::Win32::Graphics::Direct3D11::ID3D11Device;
                        use windows::core::Interface;
                        let raw = self.d3d11 as *mut c_void;
                        // SAFETY: the renderer owns this device throughout the stream.
                        let presenter = unsafe { ID3D11Device::from_raw_borrowed(&raw) }
                            .ok_or("missing D3D11 presenter")?;
                        session = session.prepare_output(presenter).map_err(|error| {
                            format!("native D3D12VA output sharing refused: {error}")
                        })?;
                    }
                    session.keep_waiting(self.waiting);
                    eprintln!("nightjar: video decoder {label}");
                    self.shared.set_decoder(label.to_owned(), None);
                    arm_stall_since(&mut self.stall_since_us, started);
                    self.session = Some(session);
                }

                // `Ok(None)` is HEVC/AV1 not-for-output: decoded as a reference, marked
                // not-for-output (HEVC) or hidden (AV1) by the bitstream (see the
                // `Ok(None)` arm below).
                let session = self.session.as_mut().expect("opened above");
                let was_poisoned = session.is_poisoned();
                let shared = &self.shared;
                let mut attempted = decode_d3d12_picture(session, frame.data(), parsed);
                while matches!(attempted, Err(DecodeFail::Full)) {
                    if !shared.evict_oldest() {
                        break;
                    }
                    session.restore_poison(was_poisoned);
                    attempted = decode_d3d12_picture(session, frame.data(), parsed);
                }
                match attempted {
                    Ok(Some(lease)) => {
                        submitted_any = true;
                        last_end = Some(lease.finish());
                        // Queue this shown picture now (a multi-picture AU may
                        // queue several, each with its own shape/meta; the
                        // session returns `Some` only for shown pictures).
                        // `decoded` + stall-clear stay at the entry poll's GPU
                        // confirmation (above); presented-picture accounting
                        // (decode window, queueing) stays at submit, as the
                        // presenter waits the lease fence itself.
                        let ready = session::now_us();
                        record_decode_window(&self.shared, frame.enqueue_time_us, started, ready);

                        let setup = self.setup;
                        let pts = frame_pts(frame.number, frame.rtp_timestamp);
                        // AV1 may use a smaller picture than its sequence, and the
                        // driver may require extra rows on every surface.
                        let (coded_w, coded_h) = (lease.width(), lease.height());
                        let (width, height, coded_width, coded_height, visible) =
                            resolve_picture_geometry(setup, display_w, display_h, coded_w, coded_h);
                        let meta = D3d12Meta {
                            width,
                            height,
                            coded_width,
                            coded_height,
                            ten_bit,
                            format_name: d3d12_meta_format_name(chroma444, ten_bit),
                            pts,
                            color_space: meta_color_space_for(&setup, parsed),
                            color_range: meta_color_range_for(&setup, parsed),
                            // The picture's parsed VUI transfer when the
                            // bitstream describes colour (18 for HLG, drawn as
                            // HLG by the presenter); unspecified reads through
                            // the presenter as before.
                            color_trc: meta_color_trc(transfer),
                            centred_chroma: parsed_centred_chroma(parsed),
                            hdr10_plus_peak: sei.hdr10_plus_peak,
                            dolby_vision: sei.dolby_vision,
                        };
                        let decoded = Decoded {
                            picture: Picture::D3d12Video { lease, meta },
                            setup,
                            rtp: frame.rtp_timestamp,
                            number: frame.number,
                            receive_us: frame.receive_time_us,
                            enqueue_us: frame.enqueue_time_us,
                            input_us: started,
                            ready_us: ready,
                            host_latency: frame.host_processing_latency,
                            capture_start_host_us: frame.capture_start_host_us,
                            early: 0,
                            first_block_us: 0,
                            visible,
                        };
                        self.shared.queue_pooled(decoded, self.waiting);
                    }
                    Ok(None) => {
                        // HEVC/AV1 decoded-but-not-for-output (an AV1 hidden
                        // frame): submitted as a reference, but nothing is queued
                        // or leased for presentation and no IDR is asked. The
                        // shared `decoded` counter and the stall clock advance
                        // only when the GPU confirms this submit (next frame's
                        // entry poll), never on submit return; the pacing window
                        // samples only presented pictures, so it is untouched.
                        // The AU's remaining pictures (if any) still decode.
                        submitted_any = true;
                    }
                    Err(DecodeFail::Full) => {
                        self.awaiting_idr = true;
                        return record_pipeline_full_drop(
                            &self.shared,
                            &mut self.stall_since_us,
                            &mut self.said_full,
                            started,
                            LABEL,
                        );
                    }
                    Err(DecodeFail::NeedIdr) => {
                        if !rebuilt
                            && !submitted_any
                            && parsed_is_keyframe(parsed, frame.frame_type)
                        {
                            eprintln!(
                                "nightjar: native D3D12VA recovery keyframe refused by poisoned session; rebuilding session once"
                            );
                            self.reset_for_rebuild();
                            rebuilt = true;
                            continue 'attempt;
                        }
                        self.awaiting_idr = true;
                        return Ok(DecodeStatus::NeedIdr);
                    }
                    Err(DecodeFail::ParameterChange(message)) => {
                        // In-rung rebuild, once: a parameter-identity change on a
                        // keyframe AU carries the new parameter sets, so a fresh
                        // parser + session can decode this same AU. A non-keyframe, or
                        // a second failure after the rebuild, is the sticky fallback
                        // exactly as before (`rebuilt` is the once-guard; the retry's
                        // own failure lands here with it set).
                        // `!submitted_any`: the rebuild re-parses and re-decodes
                        // the whole AU, which is only sound before its first
                        // picture was submitted (a later picture's rebuild would
                        // queue the earlier ones twice).
                        if !rebuilt
                            && !submitted_any
                            && super::rebuild_decision(
                                super::RebuildKind::ParameterChange,
                                parsed_is_keyframe(parsed, frame.frame_type),
                            )
                        {
                            eprintln!(
                                "nightjar: native D3D12VA parameter change on a keyframe ({message}); rebuilding the session and retrying this access unit once"
                            );
                            self.reset_for_rebuild();
                            rebuilt = true;
                            continue 'attempt;
                        }
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        return Err(message);
                    }
                    Err(DecodeFail::StaleDpb { why, lost }) => {
                        if (self.awaiting_idr || was_poisoned)
                            && !rebuilt
                            && !submitted_any
                            && parsed_is_keyframe(parsed, frame.frame_type)
                        {
                            eprintln!(
                                "nightjar: native D3D12VA stale DPB on recovery keyframe ({why}); rebuilding session once"
                            );
                            self.reset_for_rebuild();
                            rebuilt = true;
                            continue 'attempt;
                        }
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        // Refused before anything was submitted, so the session is as good as
                        // before the picture; only what it refers to was lost.
                        if lost
                            && !self.awaiting_idr
                            && !parsed_is_keyframe(parsed, frame.frame_type)
                            && !self.losses.keep_happening(started)
                        {
                            eprintln!("nightjar: {LABEL}: {why}; asking for a key frame");
                            self.awaiting_idr = true;
                            return Ok(DecodeStatus::NeedIdr);
                        }
                        return Err(why);
                    }
                    Err(DecodeFail::Fatal(message)) => {
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        return Err(message);
                    }
                }
            } // for (parsed, shape) in pictures
            if std::mem::take(&mut self.awaiting_idr) {
                // The GPU gets its whole 1.5 s to confirm the key frame that ended the wait.
                self.stall_since_us = Some(started);
            }
            // Every picture of the AU decoded (or was not for output); the
            // AU's decode time counts once, however many pictures it carried.
            let ready = session::now_us();
            self.shared
                .counters
                .record_decode_us(ready.saturating_sub(started));
            if let Some(finish) = last_end {
                self.chip.watch(&self.shared, started, finish);
            }
            return Ok(DecodeStatus::Ok);
        }
    }
}

/// Whether a `D3d12DecodeError` is one of the three session identity refusals:
/// the H.264 `SessionSizing::check` (codec/depth/chroma/coded size/refs differ
/// from open), the HEVC params-identity check, or the AV1 sequence-identity
/// check — all raised as the typed [`D3d12DecodeError::ParameterChange`], as
/// opposed to the many other `BadParams` (field pictures, picture derivations,
/// wrong-session submissions) a fresh session would refuse again.
fn rebuild_kind(error: &D3d12DecodeError) -> super::RebuildKind {
    match error {
        D3d12DecodeError::ParameterChange(_) => super::RebuildKind::ParameterChange,
        _ => super::RebuildKind::Other,
    }
}

/// A decode attempt's failure, normalized so the submit tail (eviction/IDR recovery
/// vs sticky fallback) is one path.
#[derive(Debug)]
enum DecodeFail {
    /// Every output resource is shown already: evict queued backlog or drop & ask IDR.
    Full,
    /// Session is waiting on an IDR (e.g., poisoned after an unrecoverable drop): skip cleanly.
    NeedIdr,
    /// The session refused because the parameter identity changed under it
    /// (see `rebuild_kind`): on a keyframe the submit retries this AU once on
    /// a rebuilt session, otherwise it is the sticky fallback.
    ParameterChange(String),
    /// The picture does not fit the pictures held: a reference is missing (`lost`), which asks
    /// for a key frame, or there is no slot for it (`ReferenceEvicted`), which is fatal. On a
    /// recovery keyframe either takes one session rebuild.
    StaleDpb {
        why: String,
        lost: bool,
    },
    Fatal(String),
}

fn map_d3d12_error(error: D3d12DecodeError) -> DecodeFail {
    match error {
        D3d12DecodeError::PipelineFull => DecodeFail::Full,
        D3d12DecodeError::Poisoned => DecodeFail::NeedIdr,
        error if rebuild_kind(&error) == super::RebuildKind::ParameterChange => {
            DecodeFail::ParameterChange(format!("native D3D12VA decode failed: {error}"))
        }
        error @ (D3d12DecodeError::MissingReference | D3d12DecodeError::ReferenceEvicted) => {
            DecodeFail::StaleDpb {
                why: format!("native D3D12VA decode failed: {error}"),
                lost: matches!(error, D3d12DecodeError::MissingReference),
            }
        }
        other => DecodeFail::Fatal(format!("native D3D12VA decode failed: {other}")),
    }
}

fn decode_d3d12_picture(
    session: &mut Session,
    au: &[u8],
    parsed: &Parsed,
) -> Result<Option<OutputLease>, DecodeFail> {
    match parsed {
        Parsed::H264(info) => session
            .decode_picture_h264(au, info)
            .map(Some)
            .map_err(map_d3d12_error),
        Parsed::Hevc(info) => session
            .decode_picture_hevc(au, info)
            .map_err(map_d3d12_error),
        Parsed::Av1(info) => session
            .decode_picture_av1(au, info)
            .map_err(map_d3d12_error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_hevc() -> VideoSetup {
        VideoSetup {
            format: nightjar_core::sdp::VIDEO_FORMAT_H265,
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

    #[test]
    #[ignore = "requires a Direct3D 12 video device on adapter 0"]
    fn d3d12_loss_patterns_host_repairs_match_full_decode() {
        use super::super::loss_clips;
        for (codec, full, wire) in loss_clips::host_pairs() {
            let full = crate::mp4::read(full).unwrap();
            let wire = crate::mp4::read(wire).unwrap();
            assert_eq!((full.samples.len(), wire.samples.len()), (64, 56));
            let expected = native_check::tests::software(codec, &full, 64);
            let codec = match codec {
                crate::media::Codec::H264 => Codec::H264,
                crate::media::Codec::Hevc => Codec::Hevc,
                crate::media::Codec::Av1 => unreachable!(),
            };
            let actual = decode_clips(codec)(&wire, 56).unwrap();
            assert_eq!(actual.len(), 56);
            for (pixels, index) in actual.iter().zip(loss_clips::survivors()) {
                assert!(pixels == &expected[index], "{codec:?} host frame {index}");
            }
        }
    }

    #[test]
    #[ignore = "requires a Direct3D 12 video device on adapter 0"]
    fn d3d12_loss_patterns_match_full_software_decode() {
        use super::super::loss_clips;
        for (name, codec, bytes) in loss_clips::clips() {
            let full = crate::mp4::read(bytes).unwrap();
            let expected = native_check::tests::software(codec, &full, 60);
            assert_eq!(expected.len(), 60);
            let codec = match codec {
                crate::media::Codec::H264 => Codec::H264,
                crate::media::Codec::Hevc => Codec::Hevc,
                crate::media::Codec::Av1 => unreachable!(),
            };
            for (case, kept) in loss_clips::patterns() {
                let mut clip = full.clone();
                clip.samples = kept.iter().map(|&i| full.samples[i].clone()).collect();
                let actual = decode_clips(codec)(&clip, kept.len()).unwrap();
                assert_eq!(actual.len(), kept.len(), "{name} {case}");
                for (pixels, index) in actual.iter().zip(kept) {
                    assert!(pixels == &expected[index], "{name} {case} frame {index}");
                }
            }
        }
    }

    #[test]
    fn cancelled_preparation_can_finish_after_drop() {
        let (resume, wait) = std::sync::mpsc::channel();
        let (finished, done) = std::sync::mpsc::channel();
        let task: Preparation = std::thread::spawn(move || {
            wait.recv().unwrap();
            finished.send(()).unwrap();
            Err("cancelled".into())
        });
        let mut driver = D3d12Direct::new(
            small_hevc(),
            Shared::new(Arc::new(|| {}), 8),
            std::ptr::null_mut(),
        );
        driver.pending_device = Some(task);
        let (dropped, observed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(driver);
            dropped.send(()).unwrap();
        });
        observed
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        resume.send(()).unwrap();
        done.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }

    #[test]
    fn a_stream_prepares_its_device_before_the_first_picture() {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
        };
        use windows::core::Interface;

        let mut presenter: Option<ID3D11Device> = None;
        // SAFETY: a plain device of Windows' software renderer, alive until the test ends.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut presenter),
                None,
                None,
            )
        }
        .unwrap();
        let presenter = presenter.unwrap();
        let mut driver = D3d12Direct::new(
            small_hevc(),
            Shared::new(Arc::new(|| {}), 8),
            presenter.as_raw(),
        );
        let worker = driver.pending_device.take().expect("a worker started");
        // The software renderer decodes nothing: its device is kept, whatever it says to the queue.
        assert!(finish_preparation(worker).is_some());
    }

    #[test]
    fn failed_preparation_allows_synchronous_retry() {
        let task = std::thread::spawn(|| Err("device unavailable".to_owned()));
        assert!(finish_preparation(task).is_none());
    }

    #[test]
    fn rung_gate_needs_every_condition() {
        // (env, codec, ten_bit, chroma444, packing, refused, presenter_ready)
        let base = (true, Codec::H264, false, false, 0u8, false, true);
        assert!(
            rung_eligible(base.0, base.1, base.2, base.3, base.4, base.5, base.6),
            "all conditions met opens the rung"
        );
        assert!(
            !rung_eligible(false, base.1, base.2, base.3, base.4, base.5, base.6),
            "env off"
        );
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            assert!(
                rung_eligible(base.0, codec, base.2, base.3, base.4, base.5, base.6),
                "{codec:?} 8-bit opens the rung"
            );
        }
        // 10-bit: HEVC/AV1 open (P010 presented); H.264 refuses (8-bit only).
        for codec in [Codec::Hevc, Codec::Av1] {
            assert!(
                rung_eligible(base.0, codec, true, base.3, base.4, base.5, base.6),
                "{codec:?} 10-bit opens the rung (P010)"
            );
        }
        assert!(
            !rung_eligible(true, Codec::H264, true, false, 0, false, true),
            "H.264 10-bit stays refused (8-bit only, never downconverted)"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, true, base.4, base.5, base.6),
            "unpacked planar 4:4:4 (no surface format)"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, base.3, 1, base.5, base.6),
            "packed without 4:4:4"
        );
        // Packed 4:4:4: HEVC/AV1 at 8 bits (AYUV) and 10 bits (Y410) open; H.264
        // 4:4:4 stays refused (no packed H.264 profile in scope), and unpacked
        // planar 4:4:4 or any other packing value stays refused for every codec.
        for codec in [Codec::Hevc, Codec::Av1] {
            assert!(
                rung_eligible(true, codec, false, true, 1, false, true),
                "{codec:?} packed 4:4:4 8-bit opens the rung (AYUV)"
            );
            assert!(
                rung_eligible(true, codec, true, true, 1, false, true),
                "{codec:?} packed 4:4:4 10-bit opens the rung (Y410)"
            );
            assert!(
                !rung_eligible(true, codec, false, true, 0, false, true),
                "{codec:?} unpacked planar 4:4:4 stays refused"
            );
            assert!(
                !rung_eligible(true, codec, false, true, 2, false, true),
                "{codec:?} packing 2 stays refused"
            );
        }
        assert!(
            !rung_eligible(true, Codec::H264, false, true, 1, false, true),
            "H.264 packed 4:4:4 stays refused"
        );
        assert!(
            !rung_eligible(true, Codec::H264, true, true, 1, false, true),
            "H.264 packed 4:4:4 10-bit stays refused"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, base.3, base.4, true, base.6),
            "refused this stream"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, base.3, base.4, base.5, false),
            "presenter cannot show its pictures yet"
        );
    }

    #[test]
    fn as_many_pictures_may_wait_as_the_pacer_holds() {
        for (fps, waiting) in [
            (60, 13),
            (120, 16),
            (240, 22),
            (360, 28),
            (480, 34),
            (1000, 59),
        ] {
            assert_eq!(output_waiting(true, 8, fps), waiting, "{fps} FPS");
        }
        assert_eq!(
            output_waiting(true, 8, 10_000) + HELD_BEYOND_WAITING + 1,
            MAX_TRANSIENT_OUTPUTS,
            "within what one session makes"
        );
        assert_eq!(output_waiting(false, 2, 240), 3, "other pacing holds few");
        assert_eq!(output_waiting(true, 8, 0), output_waiting(true, 8, 1));
    }

    #[test]
    fn a_small_av1_picture_is_shown_from_the_sequences_largest_texture() {
        let clip = crate::mp4::read(crate::latency_bench::AV1_CLIP).unwrap();
        let mut info = crate::native_decode::Av1Parser::new()
            .parse_access_unit(&clip.samples[0])
            .unwrap();
        let texture = (info.params.max_frame_width, info.params.max_frame_height);
        let small = (texture.0 / 2, texture.1 / 2);
        (info.frame.upscaled_width, info.frame.frame_height) = small;
        info.frame.frame_width = small.0;
        // Rendered at the full size, which scaling the small picture up gives.
        (info.frame.render_width, info.frame.render_height) = texture;
        let parsed = Parsed::Av1(Box::new(info));
        let (w, h) = parsed_display_size(&parsed);
        assert_eq!((w, h), small, "none of the rest");
        let padded = texture.1.next_multiple_of(32);
        let (_, _, width, height, crop) =
            resolve_picture_geometry(small_hevc(), w, h, texture.0, padded);
        assert_eq!((width, height), (texture.0 as i32, padded as i32));
        assert_eq!(crop, Some((small.0 as i32, small.1 as i32)));
    }

    #[test]
    fn meta_format_name_names_the_leased_format_by_chroma_and_depth() {
        assert_eq!(d3d12_meta_format_name(false, false), "nv12");
        assert_eq!(d3d12_meta_format_name(false, true), "p010");
        assert_eq!(d3d12_meta_format_name(true, false), "ayuv");
        assert_eq!(d3d12_meta_format_name(true, true), "y410");
    }

    #[test]
    fn presenter_wiring_gates_the_rung_on_its_lease_contract() {
        // Pin the presenter entry itself (via the `VideoTexture` type path: the
        // `upload` module is private to `present`, the method is `pub(crate)`), so
        // deleting `upload_d3d12` fails to compile here; also pin the lease contract
        // the presenter waits on, plus the wiring flag actually gating the rung.
        let _upload_entry = crate::stream::present::VideoTexture::upload_d3d12;
        let _lease_wait = crate::native_decode::d3d12_decode::OutputLease::wait;
        let _lease_format = crate::native_decode::d3d12_decode::OutputLease::format;
        assert!(
            d3d12_presenter_wired(),
            "this module compiles only where upload_d3d12 exists (Windows)"
        );
        assert!(
            rung_eligible(
                true,
                Codec::H264,
                false,
                false,
                0,
                false,
                d3d12_presenter_wired()
            ),
            "a wired presenter opens the rung (a D3D11 device is required at the call site)"
        );
        assert!(
            !rung_eligible(true, Codec::H264, false, false, 0, false, false),
            "an unwired presenter refuses the rung"
        );
    }

    #[test]
    fn param_change_classifier_matches_only_the_session_identity_refusals() {
        // The typed ParameterChange variant of the three identity checks
        // (SessionSizing::check for H.264, the params-identity checks for
        // HEVC/AV1 in d3d12_decode) classifies as ParameterChange; the same
        // wording carried by BadParams, every other BadParams, and every
        // non-BadParams variant stays Other, so a malformed picture can never
        // trigger a rebuild and classification never depends on the message.
        use super::super::RebuildKind;
        for why in [
            "sizing changed",
            "HEVC params changed",
            "AV1 sequence changed",
        ] {
            assert_eq!(
                rebuild_kind(&D3d12DecodeError::ParameterChange(why)),
                RebuildKind::ParameterChange,
                "identity refusal: {why}"
            );
            assert_eq!(
                rebuild_kind(&D3d12DecodeError::BadParams(why)),
                RebuildKind::Other,
                "BadParams wording must not classify: {why}"
            );
        }
        for error in [
            D3d12DecodeError::BadParams("H.264 session parameters are missing"),
            D3d12DecodeError::BadParams("picture carries no H.264 session parameters"),
            D3d12DecodeError::BadParams("field pictures are not supported in Phase 3"),
            D3d12DecodeError::BadParams("HEVC picture submitted to a non-HEVC session"),
            D3d12DecodeError::BadParams("AV1 picture submitted to a non-AV1 session"),
            D3d12DecodeError::BadParams("AV1 film grain cb_offset exceeds the DXVA i16 field"),
            D3d12DecodeError::PipelineFull,
            D3d12DecodeError::Poisoned,
            D3d12DecodeError::Timeout,
            D3d12DecodeError::Overflow,
        ] {
            assert_eq!(
                rebuild_kind(&error),
                RebuildKind::Other,
                "non-identity refusal: {error:?}"
            );
        }
    }

    #[test]
    fn poisoned_and_full_errors_recover_with_idr_instead_of_fatal_fallback() {
        assert!(matches!(
            map_d3d12_error(D3d12DecodeError::PipelineFull),
            DecodeFail::Full
        ));
        assert!(matches!(
            map_d3d12_error(D3d12DecodeError::Poisoned),
            DecodeFail::NeedIdr
        ));
        assert!(matches!(
            map_d3d12_error(D3d12DecodeError::MissingReference),
            DecodeFail::StaleDpb { lost: true, .. }
        ));
        assert!(matches!(
            map_d3d12_error(D3d12DecodeError::ReferenceEvicted),
            DecodeFail::StaleDpb { lost: false, .. }
        ));
        assert!(matches!(
            map_d3d12_error(D3d12DecodeError::ParameterChange("sizing changed")),
            DecodeFail::ParameterChange(_)
        ));
        assert!(matches!(
            map_d3d12_error(D3d12DecodeError::Timeout),
            DecodeFail::Fatal(_)
        ));
    }

    #[test]
    #[ignore = "requires a Direct3D 12 video device on adapter 0"]
    fn built_in_check_clips_pass_on_adapter_zero() {
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            assert_eq!(
                native_check::passed(
                    native_check::Key::new(LABEL, "adapter0", codec),
                    decode_clips(codec)
                ),
                Ok(()),
                "{codec:?}"
            );
        }
    }
}
