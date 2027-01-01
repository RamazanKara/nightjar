//! Shared session configuration, renderer callbacks, timing and statistics.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

use super::{net, ChunkBatch, PacketPath, RoamingConfig, Timeline, VideoChunk};
use crate::audio::AudioStats;
use crate::connect::jumbo_memory::JumboPath;
use crate::control::{ConnectionStatus, ControlEvent};
use crate::stream_settings::{AudioConfiguration, OpusConfig, StreamConfig};
use crate::video::{Frame, VideoStats};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
/// Microseconds on the session's monotonic clock (`LiGetMicroseconds`). Frame receive and
/// enqueue times use it.
#[inline]
pub fn now_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Termination codes the session itself reports, besides the host's
/// ([`crate::control::events::termination`]) and socket errors.
pub mod error {
    pub use crate::control::model::termination::*;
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
    /// The Dolby codecs the host would send for this stream's channels (AC3, E-AC3),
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
    #[doc(hidden)]
    pub flag: Arc<AtomicBool>,
    wake: InterruptWake,
}

impl std::fmt::Debug for Interrupt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interrupt")
            .field("interrupted", &self.is_interrupted())
            .finish()
    }
}

#[doc(hidden)]
pub struct InterruptGuard {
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
    #[doc(hidden)]
    pub fn on_interrupt(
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
    /// The control connection's round-trip time and its variance.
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
