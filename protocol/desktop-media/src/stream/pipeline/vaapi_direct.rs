//! Native VA-API pipeline driver (Linux, when native decoders are enabled): each access unit
//! goes through the Phase 1 parser into the `vaapi_decode` session, and each picture that comes
//! out is queued as [`Picture::VaapiVideo`] with its surface lease. The session opens on the
//! first key frame, on the render node FFmpeg's VA-API decoder would open on.
//!
//! Decoding is synchronous: a picture is queued once the GPU has finished it, so a picture the
//! GPU could not decode is found here and never shown.
//!
//! What a lost frame causes (a missing reference, a decode error, every surface in use) asks for
//! a key frame and keeps the session. What the session cannot do at all is an `Err`, which the
//! caller turns into FFmpeg for the rest of the stream. Changed stream parameters rebuild the
//! session on a key frame, once for each access unit; surfaces leased from the old session stay
//! valid until their leases drop.
//!
//! Before the first stream the device has to decode a short clip right (`native_check`).
//!
//! 8-bit 4:2:0 only: the presenter's DMA-BUF import takes NV12.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use nightjar_core::session::{self, DecodeStatus, VideoSetup};
use nightjar_core::video::Frame;

use super::native_common::{
    AllCodecParsers, DmabufMetaInput, Losses, ParseErrorCtx, Parsed, build_dmabuf_meta,
    finish_rebuild, frame_pts, handle_parse_error, native_codec_of, parsed_display_size,
    parsed_is_keyframe, record_decode_window, record_pipeline_full_drop, resolve_picture_geometry,
    starts_with_keyframe,
};
use super::{Decoded, Shared, native_check};
use crate::dmabuf::ExportError;
use crate::linux_video;
use crate::media::{self, Picture};
use crate::native_decode::vaapi_decode::{VaSessionParams, VaapiDecodeError, read_nv12};
use crate::native_decode::{Codec, VaapiOutputLease, VaapiSession};

const LABEL: &str = "native VA-API";

/// The decoder name the rung announces.
pub(super) fn decoder_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "h264 vaapi (direct)",
        Codec::Hevc => "hevc vaapi (direct)",
        Codec::Av1 => "av1 vaapi (direct)",
    }
}

/// Whether render node `node` (FFmpeg's default device for none) decodes 8-bit `codec` with a VA
/// driver of its own: one that wraps another API is left out, as it is for FFmpeg.
pub(super) fn device_decodes(node: Option<u32>, codec: Codec) -> bool {
    device_decodes_with(node, codec, true)
}

/// Whether the device decodes `codec`, without logging its name: for `--check-decoders`.
pub(super) fn device_decodes_quiet(node: Option<u32>, codec: Codec) -> bool {
    device_decodes_with(node, codec, false)
}

fn device_decodes_with(node: Option<u32>, codec: Codec, log: bool) -> bool {
    let forced = crate::stream::env_flag(linux_video::FORCE_VAAPI_ENVIRONMENT) == Some(true);
    let name = match codec {
        Codec::H264 => "h264",
        Codec::Hevc => "hevc",
        Codec::Av1 => "av1",
    };
    let identity = if log {
        media::vaapi_device(node)
    } else {
        media::vaapi_device_quiet(node)
    };
    identity.is_ok_and(|device| {
        !linux_video::vaapi_plan(Ok(&device.vendor), forced).skip && device.decodes(name)
    })
}

/// The GPU, driver version and render node a check result belongs to.
fn device_key(node: Option<u32>, codec: Codec) -> native_check::Key {
    // iHD's vendor string identifies the driver but can be identical across generations.
    // Bind the result to the PCI device on the node the native session will actually open.
    let minor = node.or_else(|| {
        let path = crate::native_decode::vaapi_decode::render_node_paths()
            .into_iter()
            .next()?;
        crate::dmabuf::render_node_minor(std::path::Path::new(&path).file_name()?.to_str()?)
    });
    let gpu = minor
        .and_then(|minor| {
            let path = std::path::PathBuf::from(format!("/sys/class/drm/renderD{minor}/device"));
            let model = std::fs::read_to_string(path.join("device")).ok()?;
            Some(format!(
                "{}|{}",
                path.canonicalize().ok()?.display(),
                model.trim()
            ))
        })
        .unwrap_or_else(|| "unknown".into());
    let device = match media::vaapi_device_quiet(node) {
        Ok(identity) => format!("{gpu}|{}", identity.vendor),
        Err(error) => format!("node={node:?}|unavailable:{error}"),
    };
    native_check::Key::new(LABEL, device, codec)
}

/// Decodes the first `pictures` access units of `clip` and returns every shown picture as tight
/// NV12, for the clip checks.
fn decode_clips(
    node: Option<u32>,
    codec: Codec,
) -> impl FnMut(&crate::mp4::Clip, usize) -> Result<Vec<Vec<u8>>, String> + Send + 'static {
    move |clip, pictures| {
        if !device_decodes(node, codec) {
            return Err("the device has no VA driver of its own that decodes it".into());
        }
        let mut decoder = Standalone::new(node, codec);
        let mut frames = Vec::new();
        for data in clip.samples.iter().take(pictures) {
            for lease in decoder.decode(data)? {
                frames.push(read_nv12(
                    &lease,
                    usize::from(clip.width),
                    usize::from(clip.height),
                )?);
            }
        }
        Ok(frames)
    }
}

/// This key never goes to disk or needs to open the driver.
pub(super) fn check_key(node: Option<u32>, codec: Codec) -> native_check::Key {
    native_check::Key::new(LABEL, format!("node={node:?}"), codec)
}

fn start_check(node: Option<u32>, codec: Codec) {
    native_check::start(
        check_key(node, codec),
        move || {
            if !device_decodes(node, codec) {
                return Err("the device has no VA driver of its own that decodes it".into());
            }
            Ok(device_key(node, codec))
        },
        decode_clips(node, codec),
    );
}

pub(super) fn device_decodes_right(node: Option<u32>, codec: Codec) -> Result<(), String> {
    start_check(node, codec);
    native_check::answer(check_key(node, codec), native_check::PATIENCE)
}

/// Whether the device decodes the built-in clips right now, without the remembered answer.
pub(super) fn device_decodes_right_fresh(node: Option<u32>, codec: Codec) -> Result<(), String> {
    native_check::check_now(&device_key(node, codec), decode_clips(node, codec))
}

/// Asks that in the background for the codecs most streams have.
pub(super) fn check_ahead(node: Option<u32>) {
    for codec in [Codec::Hevc, Codec::H264] {
        start_check(node, codec);
    }
}

/// The decoder without a stream, for the checks.
pub(super) struct Standalone {
    node: Option<u32>,
    codec: Codec,
    parsers: AllCodecParsers,
    session: Option<VaapiSession>,
}

impl Standalone {
    pub(super) fn new(node: Option<u32>, codec: Codec) -> Self {
        Self {
            node,
            codec,
            parsers: AllCodecParsers::new(),
            session: None,
        }
    }

    /// Decodes an access unit and returns the pictures it shows once the GPU has finished them.
    pub(super) fn decode(&mut self, data: &[u8]) -> Result<Vec<VaapiOutputLease>, String> {
        fn text(error: impl std::fmt::Display) -> String {
            error.to_string()
        }
        let mut shown = Vec::new();
        for parsed in &self
            .parsers
            .parse_access_unit(self.codec, data)
            .map_err(text)?
        {
            if self.session.is_none() {
                let params = session_params(parsed).map_err(text)?;
                self.session = Some(VaapiSession::open_node(self.node, params, 2).map_err(text)?);
            }
            let session = self.session.as_mut().expect("opened above");
            let lease = decode(session, data, parsed).map_err(text)?;
            lease.finish().map_err(ExportError::into_message)?;
            if is_shown(parsed) {
                shown.push(lease);
            }
        }
        Ok(shown)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyChangeAction {
    Keep,
    RebuildSession,
    Refuse,
}

/// Whether the session opened for `opened` decodes a picture of `incoming`. A VA config and its
/// surfaces are fixed once made, so any change takes a new session, on a key frame and once for
/// each access unit, or FFmpeg.
fn classify_key_change(
    opened: &VaSessionParams,
    incoming: &VaSessionParams,
    is_keyframe: bool,
    already_rebuilt: bool,
) -> KeyChangeAction {
    if opened == incoming {
        KeyChangeAction::Keep
    } else if !already_rebuilt
        && super::rebuild_decision(super::RebuildKind::ParameterChange, is_keyframe)
    {
        KeyChangeAction::RebuildSession
    } else {
        KeyChangeAction::Refuse
    }
}

fn session_params(parsed: &Parsed) -> Result<VaSessionParams, VaapiDecodeError> {
    match parsed {
        Parsed::H264(info) => VaSessionParams::h264(&info.params),
        Parsed::Hevc(info) => VaSessionParams::hevc(&info.params),
        Parsed::Av1(info) => VaSessionParams::av1(&info.params),
    }
}

/// Whether the stream shows the picture and does not only predict from it.
fn is_shown(parsed: &Parsed) -> bool {
    match parsed {
        Parsed::H264(_) => true,
        Parsed::Hevc(info) => info.pic_output_flag,
        Parsed::Av1(info) => info.frame.show_frame || info.frame.show_existing_frame,
    }
}

fn decode(
    session: &mut VaapiSession,
    data: &[u8],
    parsed: &Parsed,
) -> Result<VaapiOutputLease, VaapiDecodeError> {
    match parsed {
        Parsed::H264(info) => session.decode_h264(data, info),
        Parsed::Hevc(info) => session.decode_hevc(data, info),
        Parsed::Av1(info) => session.decode_av1(data, info),
    }
}

/// Live native VA-API decoder state owned by [`super::Decoder`].
pub(super) struct VaapiDirect {
    setup: VideoSetup,
    shared: Arc<Shared>,
    codec: Codec,
    /// The render node to decode on, FFmpeg's default device for none.
    node: Option<u32>,
    /// Pictures that may wait for the presenter (`ffmpeg::pool_waiting`).
    waiting: usize,
    parsers: AllCodecParsers,
    session: Option<VaapiSession>,
    /// A frame was lost to the session: nothing decodes until the next key frame.
    awaiting_idr: bool,
    losses: Losses,
    stall_since_us: Option<u64>,
    said_full: bool,
    rebuilds: u64,
}

impl VaapiDirect {
    pub(super) fn new(
        setup: VideoSetup,
        shared: Arc<Shared>,
        node: Option<u32>,
        waiting: usize,
    ) -> Self {
        Self {
            setup,
            shared,
            codec: native_codec_of(&setup),
            node,
            waiting,
            parsers: AllCodecParsers::new(),
            session: None,
            awaiting_idr: false,
            losses: Losses::default(),
            stall_since_us: None,
            said_full: false,
            rebuilds: 0,
        }
    }

    /// Leaves the device's decoder out of the streams after this one, until Nightjar restarts,
    /// and returns the key it refused.
    pub(super) fn leave_out(&self, reason: &str) -> native_check::Key {
        let key = check_key(self.node, self.codec);
        native_check::refuse(key.clone(), reason);
        key
    }

    /// Drops the session and the parser state, so that decoding the same key frame again seeds
    /// both anew. Leases keep their old session alive.
    fn reset_for_rebuild(&mut self) {
        self.session = None;
        self.awaiting_idr = false;
        self.parsers.reset(self.codec);
        finish_rebuild(
            &mut self.stall_since_us,
            &mut self.said_full,
            &mut self.rebuilds,
        );
    }

    /// The picture is lost, and so is what refers to it.
    fn lost(&mut self, why: impl std::fmt::Display) -> Result<DecodeStatus, String> {
        if self.losses.keep_happening(session::now_us()) {
            return Err(self.failed(format_args!("keeps losing pictures: {why}")));
        }
        eprintln!("nightjar: {LABEL}: {why}; asking for a key frame");
        self.awaiting_idr = true;
        self.count_error();
        Ok(DecodeStatus::NeedIdr)
    }

    /// The reason to leave the stream to FFmpeg.
    fn failed(&self, why: impl std::fmt::Display) -> String {
        self.count_error();
        format!("{LABEL} {why}")
    }

    fn count_error(&self) {
        self.shared
            .counters
            .decode_errors
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Submits one access unit. `Err` says why FFmpeg has to take the stream.
    pub(super) fn submit_frame(&mut self, frame: &Frame) -> Result<DecodeStatus, String> {
        let started = session::now_us();
        let waiting = self.awaiting_idr || self.session.is_none();
        let mut rebuilt = false;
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
                            backend_label: LABEL,
                            codec: self.codec,
                        },
                        error,
                    );
                }
            };
            if waiting && !starts_with_keyframe(&pictures, frame.frame_type) {
                return Ok(DecodeStatus::NeedIdr);
            }
            let mut submitted_any = false;
            let mut last_ready = None;
            for parsed in &pictures {
                let params = session_params(parsed)
                    .map_err(|error| self.failed(format_args!("refused the stream: {error}")))?;
                let action = self.session.as_ref().map(|session| {
                    let opened = *session.params();
                    let is_keyframe = parsed_is_keyframe(parsed, frame.frame_type);
                    let retried = rebuilt || submitted_any;
                    (
                        opened,
                        classify_key_change(&opened, &params, is_keyframe, retried),
                    )
                });
                match action {
                    Some((opened, KeyChangeAction::RebuildSession)) => {
                        eprintln!(
                            "nightjar: {LABEL}: the stream changed from {opened} to {params}; opening a new session"
                        );
                        self.reset_for_rebuild();
                        rebuilt = true;
                        continue 'attempt;
                    }
                    Some((opened, KeyChangeAction::Refuse)) => {
                        return Err(self.failed(format_args!(
                            "cannot follow the stream from {opened} to {params} here"
                        )));
                    }
                    Some((_, KeyChangeAction::Keep)) => {}
                    None => {
                        let held = media::pool_extra(self.waiting) as usize;
                        let session = VaapiSession::open_node(self.node, params, held)
                            .map_err(|error| self.failed(format_args!("did not open: {error}")))?;
                        eprintln!(
                            "nightjar: video decoder {} on {} ({params})",
                            decoder_name(self.codec),
                            session.path()
                        );
                        self.session = Some(session);
                    }
                }

                let session = self.session.as_mut().expect("opened above");
                let mut decoded = decode(session, frame.data(), parsed);
                while matches!(decoded, Err(VaapiDecodeError::PipelineFull))
                    && self.shared.evict_oldest()
                {
                    decoded = decode(session, frame.data(), parsed);
                }
                submitted_any = true;
                let lease = match decoded {
                    Ok(lease) => lease,
                    Err(VaapiDecodeError::PipelineFull) => {
                        self.awaiting_idr = true;
                        return record_pipeline_full_drop(
                            &self.shared,
                            &mut self.stall_since_us,
                            &mut self.said_full,
                            started,
                            LABEL,
                        );
                    }
                    Err(error @ VaapiDecodeError::MissingReference(_)) => {
                        return self.lost(error);
                    }
                    Err(error) => return Err(self.failed(format_args!("did not decode: {error}"))),
                };
                // Asked for a hidden picture too, since the next ones predict from it.
                match lease.finish() {
                    Ok(()) if !is_shown(parsed) => continue,
                    Ok(()) => {}
                    Err(ExportError::DecodeError(error)) => return self.lost(error),
                    Err(ExportError::Export(error)) => {
                        return Err(self.failed(format_args!("did not export a picture: {error}")));
                    }
                }
                let ready = session::now_us();
                last_ready = Some(ready);
                self.stall_since_us = None;
                self.shared.counters.decoded.fetch_add(1, Ordering::Relaxed);
                record_decode_window(&self.shared, frame.enqueue_time_us, started, ready);
                self.queue(frame, parsed, lease, started, ready);
            }
            self.awaiting_idr = false;
            if let Some(ready) = last_ready {
                self.shared
                    .counters
                    .record_decode_us(ready.saturating_sub(started));
            }
            return Ok(DecodeStatus::Ok);
        }
    }

    fn queue(
        &self,
        frame: &Frame,
        parsed: &Parsed,
        lease: VaapiOutputLease,
        started: u64,
        ready: u64,
    ) {
        let (display_width, display_height) = parsed_display_size(parsed);
        let (lease_width, lease_height) = lease.coded_size();
        let (width, height, coded_width, coded_height, visible) = resolve_picture_geometry(
            self.setup,
            display_width,
            display_height,
            lease_width,
            lease_height,
        );
        let meta = build_dmabuf_meta(DmabufMetaInput {
            setup: &self.setup,
            parsed,
            width,
            height,
            coded_width,
            coded_height,
            ten_bit: false,
            pts: frame_pts(frame.number, frame.rtp_timestamp),
            session_generation: lease.generation(),
        });
        let decoded = Decoded {
            picture: Picture::VaapiVideo {
                lease: Box::new(lease),
                meta,
            },
            setup: self.setup,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_parameters_rebuild_once_on_a_key_frame() {
        let opened = VaSessionParams {
            codec: Codec::H264,
            profile: 7,
            coded_width: 1920,
            coded_height: 1088,
            max_num_ref_frames: 1,
            log2_max_frame_num_minus4: 0,
        };
        let classify = |incoming, is_keyframe, already_rebuilt| {
            classify_key_change(&opened, &incoming, is_keyframe, already_rebuilt)
        };
        assert_eq!(classify(opened, false, false), KeyChangeAction::Keep);
        for changed in [
            VaSessionParams {
                profile: 13,
                ..opened
            },
            VaSessionParams {
                coded_width: 1280,
                coded_height: 720,
                ..opened
            },
            VaSessionParams {
                max_num_ref_frames: 4,
                ..opened
            },
        ] {
            assert_eq!(
                classify(changed, true, false),
                KeyChangeAction::RebuildSession
            );
            assert_eq!(classify(changed, false, false), KeyChangeAction::Refuse);
            assert_eq!(classify(changed, true, true), KeyChangeAction::Refuse);
        }
    }
}
