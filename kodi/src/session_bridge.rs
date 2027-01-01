//! Headless `--no-display` bridge linking `nightjar-core` and `nightjar-policy` for Slice 4.
//!
//! Pairs through `nightjar-core` / `nightjar-policy` and runs a real `Session` without opening
//! `/dev/fb0` or `/dev/amstream_*`, while still enforcing the default TV-stick multi-slice HEVC
//! kernel-panic guard on incoming H.265 frames.

use std::sync::{Arc, Mutex};

use nightjar_core::hosts::pairing::pair_outcome_kind;
use nightjar_core::http::{Error as HttpError, HostClient, PairResult, ServerInfo};
use nightjar_core::session::{
    AudioRenderer, AudioSetup, DecodeStatus, HostInfo, Interrupt, Listener, Session, SessionConfig,
    Stage, StartError, VideoDecoder, VideoSetup,
};
use nightjar_core::video::{Frame, FrameType};
use nightjar_policy::hosts::PairFailureKind;

use crate::amcodec::hevc::enforce_single_slice_guard;

/// Error returned by [`pair_over_transport`].
#[derive(Debug)]
pub enum PairBridgeError {
    Transport(HttpError),
    Rejected(PairFailureKind),
}

/// Pair with a host through Nightjar's real [`HostClient::pair`] and policy failure
/// classification, returning the pinned host certificate PEM on success.
pub fn pair_with_host(
    client: &HostClient,
    server_info: &ServerInfo,
    pin: &str,
) -> Result<String, PairBridgeError> {
    let result: PairResult = client
        .pair(server_info, pin)
        .map_err(PairBridgeError::Transport)?;
    pair_outcome_kind(result, false, false).map_err(PairBridgeError::Rejected)
}

/// Counters and stage trace captured by the `--no-display` session sinks.
#[derive(Debug, Default)]
pub struct HeadlessStats {
    pub stages: Vec<Stage>,
    pub started: bool,
    pub terminated: Option<i32>,
    pub video_setup: Option<VideoSetup>,
    pub video_frames: Vec<(u32, FrameType)>,
    pub rejected_hevc_multi_slice: usize,
    pub audio_setup: Option<AudioSetup>,
    pub audio_packets: usize,
}

/// Video sink for `--no-display` mode that records frames and applies the HEVC multi-slice guard.
pub struct NoDisplayVideoSink {
    stats: Arc<Mutex<HeadlessStats>>,
    multi_slice_guard: bool,
    is_hevc: bool,
}

impl NoDisplayVideoSink {
    pub fn new(stats: Arc<Mutex<HeadlessStats>>, multi_slice_guard: bool) -> Self {
        Self {
            stats,
            multi_slice_guard,
            is_hevc: false,
        }
    }
}

impl VideoDecoder for NoDisplayVideoSink {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        // VIDEO_FORMAT_MASK_H265 bits (0x0100..0x0400 in GameStream/Moonlight SDP flags).
        self.is_hevc = (setup.format & 0x0700) != 0;
        self.stats.lock().expect("stats lock").video_setup = Some(*setup);
        Ok(())
    }

    fn start(&mut self) {}

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        if self.is_hevc && self.multi_slice_guard && enforce_single_slice_guard(frame.data()).is_err()
        {
            self.stats
                .lock()
                .expect("stats lock")
                .rejected_hevc_multi_slice += 1;
            return DecodeStatus::NeedIdr;
        }
        self.stats
            .lock()
            .expect("stats lock")
            .video_frames
            .push((frame.number, frame.frame_type));
        DecodeStatus::Ok
    }

    fn stop(&mut self) {}

    fn cleanup(&mut self) {}
}

/// Audio sink for `--no-display` mode that counts delivered Opus/PCM packets.
pub struct NoDisplayAudioSink {
    stats: Arc<Mutex<HeadlessStats>>,
}

impl NoDisplayAudioSink {
    pub fn new(stats: Arc<Mutex<HeadlessStats>>) -> Self {
        Self { stats }
    }
}

impl AudioRenderer for NoDisplayAudioSink {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        self.stats.lock().expect("stats lock").audio_setup = Some(*setup);
        Ok(())
    }

    fn start(&mut self) {}

    fn play(&mut self, sample: Option<&[u8]>) {
        if sample.is_some() {
            self.stats.lock().expect("stats lock").audio_packets += 1;
        }
    }

    fn stop(&mut self) {}

    fn cleanup(&mut self) {}
}

/// Session listener capturing stage progression and lifecycle events.
pub struct HeadlessListener {
    stats: Arc<Mutex<HeadlessStats>>,
}

impl HeadlessListener {
    pub fn new(stats: Arc<Mutex<HeadlessStats>>) -> Self {
        Self { stats }
    }
}

impl Listener for HeadlessListener {
    fn stage_starting(&self, stage: Stage) {
        self.stats.lock().expect("stats lock").stages.push(stage);
    }

    fn stage_complete(&self, _stage: Stage) {}

    fn stage_failed(&self, _stage: Stage, _code: i32) {}

    fn connection_started(&self) {
        self.stats.lock().expect("stats lock").started = true;
    }

    fn connection_terminated(&self, code: i32) {
        self.stats.lock().expect("stats lock").terminated = Some(code);
    }
}

/// Start a headless `--no-display` stream session with the TV-stick multi-slice HEVC guard on.
pub fn start_headless_stream(
    host: &HostInfo,
    config: SessionConfig,
    interrupt: &Interrupt,
) -> Result<(Session, Arc<Mutex<HeadlessStats>>), StartError> {
    let stats = Arc::new(Mutex::new(HeadlessStats::default()));
    let session = Session::start(
        host,
        config,
        Box::new(NoDisplayVideoSink::new(stats.clone(), true)),
        Box::new(NoDisplayAudioSink::new(stats.clone())),
        Arc::new(HeadlessListener::new(stats.clone())),
        interrupt,
    )?;
    Ok((session, stats))
}
