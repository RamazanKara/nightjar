//! The streaming session: the Rust counterpart of moonlight-common-c's LiStartConnection and
//! LiStopConnection. [`Session::start`] resolves the host, runs the RTSP handshake, connects
//! the control stream and starts the video, audio and input paths on their own threads;
//! [`Session::stop`] (or dropping the session) tears them down in the C's order.
//!
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors):
//! `Connection.c`, the thread and socket parts of `VideoStream.c`, `AudioStream.c` and
//! `ControlStream.c`, with Nightjar's `android_connection.c` (input-only sessions, the
//! microphone with the last stage), its network grace and video receive buffer patches.
//! Modified 2026-12-24 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to read packet and frame counters together. On 2026-12-29, pass the optional retry
//! interval to both the video and control streams at startup.
//!
//! Applications plug in a [`VideoDecoder`], an [`AudioRenderer`] and a [`Listener`]; the
//! session never decodes, renders or plays anything itself. It is platform-neutral: the
//! Android JNI bridge and the desktop clients use the same API.

mod audio;
mod audio_recv;
mod gauges;
mod net;
mod packet_trial;
pub use packet_trial::{PacketAction, PacketPath, PacketWrite};
mod roam;
mod shared;
mod start;
mod trace;
mod usb;
mod video;
mod video_recv;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use audio::AUDIO_QUEUE_BOUND;
pub use gauges::{AudioGauges, VideoGauges};
pub(crate) use net::route_toward;
pub use net::{is_nat64_with, is_on_link, is_private, ReceiveBuffer};
pub(crate) use net::local_address_toward;
pub use roam::{NetworkChange, NetworkHint, RoamingConfig};
pub(crate) use shared::Shared;
pub use video::{ChunkBatch, DECODE_UNIT_QUEUE_BOUND, VideoChunk};

use shared::{lost_code, HostWatch, Microphone, Parts};
use start::start;

use crate::audio::AudioStats;
use crate::connect::jumbo_memory::JumboPath;
pub use rubylight_wire::launch_timeline::Timeline;
use crate::control::driver::ControlHandle;
use crate::control::{
    ClientMessage, ConnectionStatus, ControlEvent, HdrMetadata, SendError,
};
use crate::input::microphone;
use crate::input::InputQueue;
use crate::rtsp::{OpusConfig, RtspOutcome};
use crate::sdp::{AudioConfiguration, StreamConfig};
use crate::video::{Frame, VideoStats};

/// Microseconds on the session's monotonic clock (`LiGetMicroseconds`). Frame receive and
/// enqueue times use it.
pub fn now_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Termination codes the session itself reports, besides the host's
/// ([`crate::control::events::termination`]) and socket errors.
pub mod error {
    pub use crate::control::events::termination::*;
    /// No video packet arrived within [`super::SessionConfig::first_video_wait`]
    /// (`ML_ERROR_NO_VIDEO_TRAFFIC`).
    pub const NO_VIDEO_TRAFFIC: i32 = -100;
    /// Video arrived but no complete key frame within 10 seconds (`ML_ERROR_NO_VIDEO_FRAME`).
    pub const NO_VIDEO_FRAME: i32 = -101;
    /// Packed 4:4:4 cannot be streamed with this host ([`crate::rtsp::RtspError::PackedRefused`],
    /// Java's `CLIENT_ERROR_PACKED_444_REFUSED`): the client may reconnect without it.
    pub const PACKED_444_REFUSED: i32 = nightjar_policy::full_chroma::PACKED_444_REFUSED;
    /// The PC is gone: its host said goodbye and closed its server (the PC shuts down, the host
    /// stopped or restarts; [`crate::host_loss`], Java's `CLIENT_ERROR_HOST_GONE`). Nothing
    /// reconnects on its own.
    pub const HOST_GONE: i32 = -108;
    /// A start code: the PC answered the handshake, but with something this engine cannot use
    /// (Java's `CLIENT_ERROR_UNUSABLE_ANSWER`). Not a timeout, so no firewall is to blame.
    pub const UNUSABLE_ANSWER: i32 = nightjar_policy::connect_text::UNUSABLE_ANSWER;
    /// A failure without an OS error code.
    pub const FAILED: i32 = -1;
}

/// Connection stages (`STAGE_*`), in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    PlatformInit = 1,
    NameResolution = 2,
    AudioStreamInit = 3,
    RtspHandshake = 4,
    ControlStreamInit = 5,
    VideoStreamInit = 6,
    InputStreamInit = 7,
    ControlStreamStart = 8,
    VideoStreamStart = 9,
    AudioStreamStart = 10,
    InputStreamStart = 11,
}

impl Stage {
    /// `LiGetStageName`.
    pub fn name(self) -> &'static str {
        match self {
            Stage::PlatformInit => "platform initialization",
            Stage::NameResolution => "name resolution",
            Stage::AudioStreamInit => "audio stream initialization",
            Stage::RtspHandshake => "RTSP handshake",
            Stage::ControlStreamInit => "control stream initialization",
            Stage::VideoStreamInit => "video stream initialization",
            Stage::InputStreamInit => "input stream initialization",
            Stage::ControlStreamStart => "control stream establishment",
            Stage::VideoStreamStart => "video stream establishment",
            Stage::AudioStreamStart => "audio stream establishment",
            Stage::InputStreamStart => "input stream establishment",
        }
    }
}

/// What the session needs to know about the host (`SERVER_INFORMATION`).
#[derive(Clone, Debug)]
pub struct HostInfo {
    /// Host name or address, as given to the HTTP client.
    pub address: String,
    /// serverinfo `appversion`, e.g. "7.1.431.-1".
    pub app_version: String,
    /// `sessionUrl0` from the launch or resume reply.
    pub rtsp_session_url: Option<String>,
    /// ServerCodecModeSupport, trusted (see `ServerInfo::trusted_codec_mode_support`).
    pub server_codec_mode_support: u32,
}

/// Where the host is: `STREAM_CFG_LOCAL`, `STREAM_CFG_REMOTE` or `STREAM_CFG_AUTO`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Location {
    Local,
    Remote,
    /// Local for a private address that is not NAT64-synthesized; otherwise remote, with
    /// the video packet size set to 1024 (IPv4, NAT64) or 1184 (IPv6).
    #[default]
    Auto,
}

#[derive(Clone, Debug, Default)]
pub struct SessionConfig {
    /// The stream; its `location` is replaced by [`SessionConfig::location`]'s decision.
    pub stream: StreamConfig,
    pub location: Location,
    /// Nightjar's network grace period (`LiSetNetworkGracePeriodMs`); see
    /// [`crate::control::driver::DriverConfig::network_grace`].
    pub network_grace: Duration,
    /// Control and input only: no video or audio threads, decoders or timeouts
    /// (Nightjar's input-only sessions).
    pub input_only: bool,
    /// Play host audio only. No decoder, input stream or microphone.
    pub speakers_only: bool,
    /// A remote monitor session (Nightjar's `AndroidRemoteMonitor`): view-only. The input
    /// stream is never started, so nothing is sent from this client, and the mouse is not
    /// wiggled to wake the host's cursor.
    pub remote_monitor: bool,
    /// Send mouse and pen motion at once instead of batching it for 1 ms (Nightjar's
    /// "Unbatched input").
    pub unbatched_input: bool,
    /// Nightjar's "Prioritize stream traffic": `SO_PRIORITY` 6 on every socket of the stream
    /// and nice -4 on the receive, decode and control threads. See [`crate::priority`].
    pub network_priority: bool,
    /// The decode priority switch's setting ([`crate::priority::decode_priority_switch`]): with
    /// direct submission and `network_priority`, VideoRecv runs at the decoder's level, and on
    /// Windows the session threads are raised. On for the desktop; Android's Debug setting
    /// "Decoder priority for receiving", on by default there and passed in by the app.
    pub receive_decode_priority: bool,
    /// Nightjar's "Group incoming video packets": the network stack may hand over several
    /// video datagrams in one read (UDP_GRO on Linux and Android, receive coalescing on
    /// Windows). On by default in the apps; off, each datagram is read on its own (Linux and
    /// Android still take `recvmmsg` batches). A Windows adapter that loses the size of a
    /// coalesced read turns it off for the stream by itself (`net::BatchReceiver`).
    pub receive_coalescing: bool,
    /// Nightjar's "Frames waiting for the decoder": complete frames that may wait for a decoder
    /// without direct submission before the queue overflows, is flushed and a key frame is
    /// requested. 0 (the default) keeps moonlight-common-c's 15, and so does anything larger
    /// ([`video::decode_queue_bound`]). A direct-submit decoder has no queue.
    pub decode_queue_bound: usize,
    /// Minimum interval between outbound `REQUEST_IDR_FRAME` (`0x0302`) control messages, and
    /// floor for decoder-driven key-frame refresh pacing. `Duration::ZERO` (the default) keeps
    /// unthrottled control-channel IDR requests and the standard `100 ms + 4 frames` decoder
    /// refresh window.
    pub idr_request_interval: Duration,
    /// How long the PC may take to its first video packet before the session ends the stream
    /// ([`error::NO_VIDEO_TRAFFIC`]). Zero (the default) keeps moonlight-common-c's ten seconds;
    /// [`nightjar_policy::launch::first_video_wait_ms`] picks it.
    pub first_video_wait: Duration,
    /// Client roaming (Experimental), with hosts that advertise it.
    pub roaming: RoamingConfig,
    /// Frame Warp: the session counts input for it, asks a host that lists 0x5543 for its
    /// model, tags and HUD mask, and feeds them in. The app hands the same state to its
    /// presenter. Motion cover (0x5559) runs through it too, with Frame Warp or alone
    /// ([`crate::frame_warp::FrameWarp::asking`]).
    pub frame_warp: Option<Arc<crate::frame_warp::FrameWarp>>,
    /// The host advertised `CursorShapeVersion` 2: cursor shape requests ask for up to 127
    /// pixels a side instead of the version 1 maximum of 96, and version 2 images carry the
    /// original extent of a cursor the host had to shrink.
    pub cursor_shape_large: bool,
    /// The host advertised `CursorShapeVersion` 3: automatic mouse mode may ask for cursor
    /// state (visibility, clip, composited) on `0x5542`.
    pub cursor_state: bool,
    /// The path the packet size was picked for: how the stream ends decides whether the next start
    /// there needs a jumbo packet test.
    pub jumbo_path: Option<JumboPath>,
    /// Auto packet sizing on a path the doctor can identify.
    pub packet_path: Option<PacketPath>,
    /// The launch this session belongs to, begun by the app; logged with the first frame.
    pub timeline: Arc<Timeline>,
}

/// The decoder's answer for a frame (`DR_OK`, `DR_NEED_IDR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeStatus {
    Ok,
    NeedIdr,
}

/// The negotiated video stream, for [`VideoDecoder::setup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoSetup {
    /// `VIDEO_FORMAT_*`.
    pub format: u32,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    pub chroma_packing: u8,
    pub logical_width: i32,
    pub logical_height: i32,
    pub color_space: i32,
    pub color_range: i32,
}

/// The video decoder (`DECODER_RENDERER_CALLBACKS`). Frames come from the decoder thread, or
/// from the receive thread when the stream's video capabilities include
/// `CAPABILITY_DIRECT_SUBMIT` (cleared for PyroWave). `stop` and `cleanup` run after those
/// threads have ended.
pub trait VideoDecoder: Send {
    /// Before any frame. An error fails the video stage with its code.
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32>;
    fn start(&mut self) {}
    fn submit(&mut self, frame: &Frame) -> DecodeStatus;
    /// The decoder wants the packets of a PyroWave records frame while it arrives
    /// ([`VideoDecoder::chunk`]). Only asked once, before the stream starts, and honoured on the
    /// decoder thread only.
    fn wants_early_chunks(&self) -> bool {
        false
    }
    /// One packet of the records envelope of the next [`VideoDecoder::submit`] frame; see
    /// [`crate::video::VideoSink::chunk`]. Chunks the decoder never sees (a full queue) are
    /// caught by the frame itself, which carries them all.
    fn chunk(&mut self, _first: bool, _flags: u32, _payload: &[u8]) {}
    /// The early chunks of one batch in arrival order, when the receiver collected several
    /// between two frames: the default hands them to [`VideoDecoder::chunk`] one at a time. A
    /// decoder that takes a run of records at once overrides this and reads each chunk's
    /// [`VideoChunk::framed`] bytes where they were staged, copying nothing; the batch's
    /// [`ChunkBatch::framed_bytes`] is a whole run in the records envelope's layout. Returns how
    /// many of the batch's chunks it took: the rest are dropped and counted, which the frame
    /// itself makes harmless.
    fn chunks(&mut self, chunks: &[VideoChunk<'_>]) -> i32 {
        for chunk in chunks {
            self.chunk(chunk.first, chunk.flags, chunk.data);
        }
        chunks.len() as i32
    }
    /// All the early chunks of one staged [`ChunkBatch`] in arrival order, the unit the decoder
    /// thread drains from the queue. The default splits the batch into descriptor slices of up
    /// to the receive batch size and hands each to [`VideoDecoder::chunks`]. A decoder that
    /// wants zero-copy runs overrides this and uses [`ChunkBatch::framed_range`] to slice a
    /// checked run straight out of the batch's single backing buffer, copying only what carries
    /// over to a later submit. Returns how many of the batch's chunks it took: the rest are
    /// dropped and counted, which the frame itself makes harmless.
    fn chunk_batch(&mut self, batch: &ChunkBatch) -> i32 {
        let mut taken = 0usize;
        let mut slices = [VideoChunk::default(); net::RECEIVE_BATCH];
        let mut start = 0;
        while start < batch.len() {
            let count = batch.fill_slices(start, &mut slices);
            if count == 0 {
                break;
            }
            let got = self.chunks(&slices[..count]);
            taken += got.clamp(0, count as i32) as usize;
            start += count;
        }
        taken.min(batch.len()) as i32
    }
    /// Every frame decodes without the one before it (PyroWave), so a frame the decoder is
    /// behind on may give way to a newer one already queued: it then goes to
    /// [`VideoDecoder::skip`] instead of [`VideoDecoder::submit`], and early chunks of a frame
    /// that is certain to be skipped are dropped. Asked on the decoder thread, and only for a
    /// frame with a newer one queued behind it; never true for a decoder that predicts from
    /// earlier frames.
    fn intra_only(&self) -> bool {
        false
    }
    /// A frame of an [`VideoDecoder::intra_only`] decoder that a newer queued frame replaces.
    /// It must leave the decoder where decoding the frame would have (the state a later frame
    /// recovers its lost parts from) without producing a picture. Any early chunks taken for
    /// it are void.
    fn skip(&mut self, _frame: &Frame) {}
    /// Whether the decoder now decoding recovers with reference frame invalidation. Asked
    /// after each frame: a decoder replaced mid-stream by one that never asked for it answers
    /// false, and the rest of the stream recovers from losses with key frames only
    /// ([`crate::video::VideoReceiver::recover_with_idr_only`]).
    fn recovers_with_rfi(&self) -> bool {
        true
    }
    fn stop(&mut self) {}
    fn cleanup(&mut self) {}
}

/// The negotiated audio stream, for [`AudioRenderer::init`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioSetup {
    pub configuration: AudioConfiguration,
    /// The high-quality configuration when high-quality surround is on, else the normal one.
    pub opus: OpusConfig,
    /// The codec of the packets [`AudioRenderer::play`] gets, one `audio_ext::CODEC_*` bit:
    /// `CODEC_OPUS`, `CODEC_PCM` (s16le samples), or `CODEC_AC3` or `CODEC_EAC3` (one whole
    /// frame per packet). Only the platform's `StreamConfig::audio_passthrough` brings anything
    /// but Opus.
    pub codec: u8,
    pub packet_duration_ms: u32,
    /// 48 samples per millisecond of packet, or sample frames per packet for Hi-Res PCM.
    pub samples_per_frame: u32,
    /// Negotiated Hi-Res PCM format (`x-rl-audio.pcmFormat`), or `None` for standard 48 kHz 16-bit.
    pub pcm_format: Option<rubylight_protocol::audio_ext::PcmFormat>,
}

/// The audio decoder and output (`AUDIO_RENDERER_CALLBACKS`). Packets come from the audio
/// decoder thread, or from the receive thread with `CAPABILITY_DIRECT_SUBMIT` in the
/// stream's audio capabilities.
pub trait AudioRenderer: Send {
    /// May init run alongside video setup? Shared media engines such as
    /// webOS NDL need the video load to finish before reading its audio mode.
    fn independent_init(&self) -> bool {
        false
    }
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32>;
    fn start(&mut self) {}
    /// A packet in [`AudioSetup::codec`] in order, or `None` for a lost one (run packet loss
    /// concealment, or play a packet's worth of silence).
    fn play(&mut self, packet: Option<&[u8]>);
    fn stop(&mut self) {}
    fn cleanup(&mut self) {}
    /// Whether `stop` and `cleanup` may still run while the next stream plays: only for a renderer
    /// that shares nothing with the next one. A sound output that hangs is then left behind.
    fn can_be_left_behind(&self) -> bool {
        false
    }
}

/// Audio received and never played (Mute audio): the PC streams as it would, and no output is
/// opened. Takes every codec, passthrough ones too, so the stream starts whatever it negotiated.
pub struct SilentAudio;

impl AudioRenderer for SilentAudio {
    fn init(&mut self, _setup: &AudioSetup) -> Result<(), i32> {
        Ok(())
    }

    fn play(&mut self, _packet: Option<&[u8]>) {}
}

/// Connection callbacks (`CONNECTION_LISTENER_CALLBACKS`), called from session threads.
pub trait Listener: Send + Sync {
    fn stage_starting(&self, _stage: Stage) {}
    fn stage_complete(&self, _stage: Stage) {}
    fn stage_failed(&self, _stage: Stage, _error: i32) {}
    fn connection_started(&self) {}
    /// The control message types the host announced, as soon as the handshake has them: before
    /// the decoder and audio renderer start, so their `start` can already ask what the host
    /// supports (the session is not returned until every stage has run).
    fn host_control_messages(&self, _messages: &[u16]) {}
    /// The packed 4:4:4 modes the host's DESCRIBE offered (`packed444::mode_bit`, 0 without),
    /// called with [`Listener::host_control_messages`]: before the decoder's setup, so it can
    /// name why a 10-bit packed request streams 8-bit, and so the client can remember them for
    /// its next launch (which comes before DESCRIBE).
    fn host_packed444_modes(&self, _modes: u8) {}
    /// The Dolby codecs the host would send for this stream's channels (`RtspOutcome::host_dolby`),
    /// so the client can suggest passthrough only where it works.
    fn host_dolby(&self, _codecs: u8) {}
    /// The HDR format this stream's ANNOUNCE asked for (one `rubylight_protocol::hdr` bit, 0 for
    /// stock HDR), with the `hdr::DV_81_FULL_RANGE` flag beside a Dolby Vision 8.1 asked for full
    /// range and `hdr::PACKED_HDR10_PLUS` on a packed 4:4:4 stream asked for with HDR10+; called
    /// with [`Listener::host_packed444_modes`]: before the decoder's setup, so
    /// it decodes what the host was actually asked for.
    fn announced_hdr_format(&self, _format: u8) {}
    /// Called alongside [`Listener::host_control_messages`] when RTSP negotiated capture-start
    /// timestamps (`x-ss-video.captureTiming:1` / `x-ml-video.captureTiming:1`).
    fn capture_timing(&self, _enabled: bool) {}
    /// The stream ended without [`Session::stop`]: the host's reason, a control stream
    /// failure, a video timeout or a socket error. Called once, on its own thread, so it may
    /// stop the session.
    fn connection_terminated(&self, _error: i32) {}
    /// Why the PC says this device's last stream failed (`RustHostLastFailure`), asked of the PC
    /// now; None without an answer. Called before [`Listener::connection_terminated`], on its
    /// thread's behalf, when the PC ended the stream in a long silence
    /// ([`Session::host_gave_up`]): only it knows whether it merely lost this device. May block; a
    /// late answer is not waited for.
    fn host_failure(&self) -> Option<String> {
        None
    }
    /// Everything else the host sends or the control stream notices: connection status,
    /// rumble, trigger rumble, motion requests, LEDs, adaptive triggers, HDR mode, controller
    /// haptics and audio, host timing, clock sync replies and cursor shapes. Called on the
    /// control thread.
    fn control_event(&self, _event: ControlEvent) {}
    fn log(&self, _message: &str) {}
    /// Something that does not stop the stream but should be seen: a socket option or thread
    /// priority the OS refused. Logged like [`Listener::log`] unless overridden.
    fn warn(&self, message: &str) {
        self.log(message);
    }
}

type InterruptWake = Arc<Mutex<Option<Box<dyn Fn() + Send + Sync>>>>;

/// Aborts a [`Session::start`] in progress from another thread (`LiInterruptConnection`).
#[derive(Clone, Default)]
pub struct Interrupt {
    pub(crate) flag: Arc<AtomicBool>,
    wake: InterruptWake,
}

impl std::fmt::Debug for Interrupt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interrupt")
            .field("interrupted", &self.is_interrupted())
            .finish()
    }
}

pub(crate) struct InterruptGuard {
    wake: InterruptWake,
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        *self.wake.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

impl Interrupt {
    pub fn interrupt(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(wake) = self.wake.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            wake();
        }
    }

    pub fn is_interrupted(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Registers a callback fired when [`Self::interrupt`] is called; fires immediately if
    /// already interrupted.
    pub(crate) fn on_interrupt(
        &self,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> InterruptGuard {
        let guard = {
            let mut slot = self.wake.lock().unwrap_or_else(|p| p.into_inner());
            *slot = Some(Box::new(wake));
            InterruptGuard {
                wake: self.wake.clone(),
            }
        };
        if self.is_interrupted()
            && let Some(wake) = self.wake.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
        {
            wake();
        }
        guard
    }
}

/// Why [`Session::start`] failed: the stage and its error code, as `stageFailed` reports.
#[derive(Debug)]
pub struct StartError {
    pub stage: Stage,
    pub code: i32,
    pub message: String,
    /// True if rolling back a partially-started session had to abandon a wedged video thread
    /// that may still borrow the decoder / GPU device.
    pub video_abandoned: bool,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} failed ({}): {}",
            self.stage.name(),
            self.code,
            self.message
        )
    }
}

impl std::error::Error for StartError {}

/// Counters and measurements of a running session.
#[derive(Clone, Copy, Debug, Default)]
pub struct SessionStats {
    /// ENet's round-trip time and its variance.
    pub rtt: Option<(Duration, Duration)>,
    pub video: VideoStats,
    pub audio: AudioStats,
    /// Frames given to the decoder.
    pub frames_submitted: u64,
    /// Frames the decoder answered with [`DecodeStatus::NeedIdr`].
    pub frames_need_idr: u64,
    /// Times the 15-frame decode queue overflowed and was flushed.
    pub decode_queue_overflows: u64,
    /// Early chunks dropped because the decoder fell behind (their frames decode whole).
    pub early_chunks_dropped: u64,
    /// Frames an intra-only decoder that had fallen behind passed over for a newer queued one
    /// (not in `frames_submitted`), and the early chunks dropped with them.
    pub frames_skipped: u64,
    pub chunks_skipped: u64,
    pub decode_queue_len: usize,
    /// Opus packets and loss markers delivered, and the pending queue.
    pub audio_packets: u64,
    pub audio_queue_len: usize,
    pub audio_queue_overflows: u64,
    pub connection_status: Option<ConnectionStatus>,
    /// Input held back during a network grace period.
    pub input_contact_lost: bool,
}

/// A running stream. Dropping it stops it.
pub struct Session {
    parts: Parts,
}

/// [`Session::input`] from any thread ([`Session::input_handle`]); input sent after the
/// session stopped is refused, as on the session itself.
#[derive(Clone)]
pub struct InputHandle(ControlHandle);

impl InputHandle {
    pub fn input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        self.0.with_input(f)
    }
}

impl Session {
    /// Connects and starts streaming; blocks until the stream runs or a stage fails. Every
    /// stage is reported to `listener` as it starts, completes or fails.
    pub fn start(
        host: &HostInfo,
        config: SessionConfig,
        video: Box<dyn VideoDecoder>,
        audio: Box<dyn AudioRenderer>,
        listener: Arc<dyn Listener>,
        interrupt: &Interrupt,
    ) -> Result<Session, StartError> {
        let jumbo_path = config.jumbo_path.clone();
        let mut parts = Parts::new(
            listener.clone(),
            config.network_priority,
            config.receive_decode_priority,
        );
        match start(
            &mut parts,
            host,
            config,
            video,
            audio,
            listener.as_ref(),
            interrupt,
        ) {
            Ok(()) => {
                parts.shared.started();
                // Only now: a start that failed says nothing about the packets.
                parts.jumbo_path = jumbo_path;
                Ok(Session { parts })
            }
            Err(mut error) => {
                // One report per attempt: the stage failure, never a termination beside it.
                if let Some(code) = parts.shared.start_failed() {
                    listener.log(&format!(
                        "The stream ended ({code}) while it started; reporting the start failure"
                    ));
                }
                listener.stage_failed(error.stage, error.code);
                error.video_abandoned = !parts.teardown();
                Err(error)
            }
        }
    }

    /// Whether the connection ended with this session's host's disconnect rather than a silence
    /// ([`ControlHandle::said_goodbye`]).
    pub fn host_said_goodbye(&self) -> bool {
        self.control_opt().is_some_and(|control| control.said_goodbye())
    }

    /// Whether the PC said that the stream failed, just back from a long silence
    /// ([`ControlHandle::gave_up`]). For the Android app, which asks the PC itself instead of in
    /// [`Listener::host_failure`].
    pub fn host_gave_up(&self) -> bool {
        self.control_opt().is_some_and(|control| control.gave_up())
    }

    /// Readies the check after the host's goodbye ([`crate::host_loss`]): `port` is the PC's HTTPS
    /// port, `gateway` this device's gateway while the PC is on its link. A connection that ends
    /// with the goodbye of a host whose server then closes (the PC shuts down, the host stops or
    /// restarts) reports [`error::HOST_GONE`]. For clients that run the check here; the Android app
    /// runs its own over both of its engines.
    pub fn watch_host(&self, port: u16, gateway: impl Fn(IpAddr) -> Option<IpAddr> + Send + Sync + 'static) {
        let (Some(remote), Some(control)) = (self.parts.remote, self.parts.control.clone()) else {
            return;
        };
        *self.parts.shared.host_watch.lock().unwrap_or_else(|p| p.into_inner()) = Some(HostWatch {
            control,
            host: SocketAddr::new(remote.ip(), port),
            gateway: Arc::new(gateway),
        });
    }

    fn control_opt(&self) -> Option<&ControlHandle> {
        self.parts.control.as_ref()
    }

    /// The control stream. Invariant, not a reachable panic: a `Session` is constructed
    /// only at the end of [`Session::start`], after `start` has stored the control handle,
    /// and teardown stops it without ever clearing the field. Callers that have a
    /// no-control answer use [`Session::control_opt`] instead.
    fn control(&self) -> &ControlHandle {
        self.control_opt()
            .expect("a started session has a control stream")
    }

    /// The negotiated stream: format, ports, encryption, host control messages and more.
    /// Invariant, not a reachable panic: `start` stores the outcome before the session is
    /// constructed and nothing ever clears it; the `&RtspOutcome` return has no `None`
    /// form for the apps that read it right after a successful start.
    pub fn outcome(&self) -> &RtspOutcome {
        self.parts
            .outcome
            .as_ref()
            .expect("a started session has negotiated")
    }

    /// The video socket's receive buffer as asked and as the OS granted it; None without video
    /// or when the size could not be read back.
    pub fn video_receive_buffer(&self) -> Option<ReceiveBuffer> {
        self.parts.video_receive_buffer
    }

    /// Bytes of video and audio datagrams received so far, FEC parity included: the stream's
    /// bandwidth on the wire, as Moonlight V+'s `LiGetRTPVideoBytesReceived` with audio added.
    pub fn wire_bytes(&self) -> u64 {
        self.parts.shared.wire_bytes.load(Ordering::Relaxed)
    }

    /// `LiGetPendingAudioDuration`: the milliseconds of audio queued for the renderer, counted
    /// in the stream codec's packets (32 ms AC3 frames, PCM's 1 to 5 ms packets, Opus's
    /// negotiated duration).
    pub fn pending_audio_ms(&self) -> u32 {
        self.parts.audio_shared.pending_ms()
    }

    /// The host's resolved address, or `None` if none was resolved.
    pub fn remote_address(&self) -> Option<SocketAddr> {
        self.parts.remote
    }

    /// Toggles client-to-host uplink `RLKA` Wi-Fi keep-awake datagrams on the video socket live
    /// (for Stream Doctor apply/undo parity with the host's downlink gap-fill).
    pub fn set_wifi_keepawake_uplink(&self, enabled: bool) {
        let interval = enabled.then_some(Duration::from_millis(u64::from(
            rubylight_protocol::wifi_keepawake::UPLINK_INTERVAL_MS,
        )));
        if let Some(handle) = self
            .parts
            .video
            .as_ref()
            .and_then(video_recv::VideoStream::ping_handle)
        {
            handle.set_keepawake(interval);
        }
    }

    /// Runs `f` on the input queue (`LiSend*`): keyboard, mouse, controllers, touch, pen,
    /// motion and battery events.
    pub fn input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        self.control().with_input(f)
    }

    /// The input queue for another thread, such as the one reading the mouse.
    pub fn input_handle(&self) -> InputHandle {
        InputHandle(self.control().clone())
    }

    /// `LiRequestIdrFrame`: drops pending invalidations and asks for a key frame.
    pub fn request_idr_frame(&self) {
        if let Some(control) = self.control_opt() {
            control.with_session(|s| s.request_idr_frame());
        }
    }

    /// Sends a control message, such as Rubylight's 0x55xx messages (phase lock reports,
    /// display caps, reconfigure, host timing requests, cursor shape requests, controller
    /// audio).
    pub fn send(&self, message: ClientMessage) -> Result<(), SendError> {
        match self.control_opt() {
            Some(control) => control.send(message),
            None => Err(SendError::Stopped),
        }
    }

    /// Sends a clock sync probe (0x5537) stamped `client_us` and returns its sequence.
    pub fn send_clock_sync_probe(&self, client_us: u64) -> Result<u32, SendError> {
        match self.control_opt() {
            Some(control) => control.with_session(|s| s.send_clock_sync_probe(client_us)),
            None => Err(SendError::Stopped),
        }
    }

    /// Sends a Vibepollo / Rubylight capture-clock probe (0x5510) stamped `client_us`.
    pub fn send_capture_clock_probe(&self, client_us: u64) -> Result<(), SendError> {
        match self.control_opt() {
            Some(control) => control.with_session(|s| s.send_capture_clock_probe(client_us)),
            None => Err(SendError::Stopped),
        }
    }

    /// The host display's HDR state and metadata (`LiGetHdrMetadata`).
    pub fn hdr(&self) -> (bool, Option<HdrMetadata>) {
        match self.control_opt() {
            Some(control) => control.with_session_quiet(|s| (s.hdr_enabled(), s.hdr_metadata())),
            None => (false, None),
        }
    }

    /// Whether a microphone stream was negotiated with encryption.
    pub fn microphone_available(&self) -> bool {
        self.parts
            .microphone
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// Sends one encoded mono Opus packet on the microphone stream.
    pub fn send_microphone(&self, opus: &[u8]) -> io::Result<()> {
        let mut guard = self
            .parts
            .microphone
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mic = guard
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "no microphone stream"))?;
        let timestamp = mic.started.elapsed().as_millis() as u32;
        if let Some(sealer) = mic.aead.as_deref_mut() {
            if opus.is_empty() || opus.len() > 1360 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "bad Opus packet size",
                ));
            }
            sealer
                .seal_opus(timestamp, opus, &mut mic.aead_buf)
                .map_err(|e| io::Error::other(e.to_string()))?;
            mic.sequence = mic.sequence.wrapping_add(1);
            return mic.socket.send_to(&mic.aead_buf, mic.target).map(|_| ());
        }
        let len = microphone::build_packet_framed_into(
            &mic.cipher,
            mic.key_id,
            mic.sequence,
            timestamp,
            opus,
            mic.single_pkcs7,
            &mut mic.packet,
        )
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad Opus packet size"))?;
        mic.sequence = mic.sequence.wrapping_add(1);
        mic.socket.send_to(&mic.packet[..len], mic.target).map(|_| ())
    }

    /// The front end's word that the network changed (Android's default network callback),
    /// and what it knows about the new one. Moves the sockets and starts a roam only when the
    /// local address toward the host changed; with the same address nothing moves, and a host
    /// that went silent starts its own attempt. On a metered network without
    /// [`RoamingConfig::metered`] roaming holds off and the network grace period decides.
    /// Returns whether a roam started, else whether the stream's connection carries on: without
    /// roaming on both sides it does while the route toward the host leaves from the address
    /// the session started on, or there is no route yet.
    pub fn network_changed(&self, hint: NetworkHint) -> NetworkChange {
        let change = if let Some(roamer) = &self.parts.roamer {
            roamer.network_changed(hint)
        } else if let Some(remote) = self.parts.remote {
            self.network_changed_on(net::local_address_toward(remote))
        } else {
            NetworkChange::CarriesOn
        };
        if change == NetworkChange::CannotContinue {
            self.parts.shared.packet_route_changed();
        }
        change
    }

    /// [`Session::network_changed`] without roaming, with the route toward the host given:
    /// for tests of a route that leaves from another address than the session started on.
    #[doc(hidden)]
    pub fn network_changed_on(&self, route: io::Result<SocketAddr>) -> NetworkChange {
        match self.parts.local {
            Some(local) => NetworkChange::standing(local, route),
            None => NetworkChange::CarriesOn,
        }
    }

    /// Simulates a roam (nightjar-cli's `--roam-at`): moves the control and media sockets to
    /// new ports on `local` (the current address without one), then starts a roam. Fails
    /// without roaming on both sides.
    pub fn roam_to(&self, local: Option<IpAddr>) -> io::Result<()> {
        self.parts
            .roamer
            .as_ref()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "roaming is off for this session (the client's setting or the host)",
                )
            })?
            .roam_to(local)
    }

    /// Moves only the control socket to `local` and starts a roam, leaving the media where
    /// they are: what [`Session::roam_to`] never does, for tests of the media following on
    /// Roamed. Fails without roaming on both sides.
    #[doc(hidden)]
    pub fn roam_control_only(&self, local: IpAddr) -> io::Result<()> {
        self.parts
            .roamer
            .as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?
            .roam_control_only(local)
    }

    /// Frames waiting in the decode queue now ([`SessionStats::decode_queue_len`] without the
    /// rest of the statistics): non-zero while the decoder is behind the stream.
    pub fn decode_queue_len(&self) -> usize {
        self.parts.video_shared.as_ref().map_or(0, |video| video.queue.len())
    }

    /// The newest video frame number and its raw 90 kHz RTP timestamp, available from
    /// the first accepted packet. Both wrap. The frame may still be incomplete or lost.
    #[cfg(any(windows, target_os = "linux"))]
    pub fn incoming_video_timestamp(&self) -> Option<(u32, u32)> {
        self.parts.video_shared.as_ref()?.incoming_video_timestamp()
    }

    /// ENet's round-trip time and its variance, while connected.
    pub fn rtt(&self) -> Option<(Duration, Duration)> {
        self.control_opt().and_then(|control| control.round_trip_time())
    }

    /// The video figures a decoder may read while it decodes, None without video. They never
    /// take the receiver's lock, which a direct-submit decoder holds while it submits.
    pub fn video_gauges(&self) -> Option<VideoGauges> {
        self.parts.video_shared.clone().map(VideoGauges)
    }

    /// The audio figures a caller may read from any thread without taking any lock.
    pub fn audio_gauges(&self) -> AudioGauges {
        AudioGauges(self.parts.audio_shared.clone())
    }

    pub fn stats(&self) -> SessionStats {
        let control = self.control_opt();
        let mut stats = SessionStats {
            rtt: control.and_then(|control| control.round_trip_time()),
            input_contact_lost: control.is_some_and(|control| control.contact_lost()),
            connection_status: control
                .map(|control| control.with_session_quiet(|s| s.connection_status())),
            audio: *self
                .parts
                .audio_shared
                .stats
                .lock()
                .unwrap_or_else(|p| p.into_inner()),
            audio_packets: self.parts.audio_shared.packets.load(Ordering::Relaxed),
            audio_queue_len: self.parts.audio_shared.queue.len(),
            audio_queue_overflows: self
                .parts
                .audio_shared
                .queue
                .overflows
                .load(Ordering::Relaxed),
            ..Default::default()
        };
        if let Some(video) = &self.parts.video_shared {
            stats.video = video.stats();
            stats.frames_submitted = video.counters.submitted.load(Ordering::Relaxed);
            stats.frames_need_idr = video.counters.need_idr.load(Ordering::Relaxed);
            stats.decode_queue_overflows = video.counters.queue_overflows.load(Ordering::Relaxed);
            stats.early_chunks_dropped = video.counters.chunks_dropped.load(Ordering::Relaxed);
            stats.frames_skipped = video.counters.frames_skipped.load(Ordering::Relaxed);
            stats.chunks_skipped = video.counters.chunks_skipped.load(Ordering::Relaxed);
            stats.decode_queue_len = video.queue.len();
        }
        stats
    }

    /// `LiStopConnection`: stops every stream; no termination is reported afterwards.
    pub fn stop(mut self) {
        let _ = self.parts.teardown();
    }

    /// Like [`Self::stop`], returning `true` when the media threads stopped cleanly or `false` if a
    /// wedged video thread was abandoned past the teardown deadline and may still hold the
    /// decoder / GPU device. Returns only once the sound output is free for the next stream, however
    /// long that takes: call it on a thread of its own.
    pub fn stop_checked(mut self) -> bool {
        self.parts.teardown() || self.parts.outlast_audio()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.parts.teardown();
    }
}

#[cfg(test)]
mod tests;
