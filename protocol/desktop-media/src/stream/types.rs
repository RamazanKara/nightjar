//! Public stream data types, teardown handles, and pure stream-control helpers.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_core::http::{App, AppRole, ClientIdentity, NativeCapabilities, ServerInfo};
use nightjar_core::session::Session;
use rubylight_protocol::control::Reconfigure;

use super::{
    MSG_HOST_NOT_PNG, MSG_HOST_UNCONVERTIBLE_IMAGE, MSG_HOST_UNREADABLE_IMAGE,
    MSG_IMAGE_CLIPBOARD_FORBIDDEN, MSG_IMAGE_CLIPBOARD_NO_ANSWER, MSG_IMAGE_TOO_LARGE,
    MSG_LOCAL_NOT_PNG, MSG_SHORTCUT_NEEDS_SYSTEM_KEYS, MSG_SHORTCUT_NOT_TAKING_INPUT, color_probe,
    overlay, pipeline, present::PacingMode, rate_change, recovery,
};
use crate::config::{
    FrameGeneration, FramePacing, HostRecord, OverlayCorner, OverlayMode, QualityMode, Settings,
    VideoScaling,
};
use crate::media::Hardware;
use crate::strings::{notice_shown, tr, trf};

pub use nightjar_desktop_config::stream_types::Display;

#[derive(Clone)]
pub struct LaunchPlan {
    pub host_id: u64,
    /// The profile used for this launch, including a split side's choice. Keep it across reconnects.
    pub profile_id: Option<u64>,
    pub record: HostRecord,
    /// What this device calls the PC: the name chosen here, else the PC's own.
    pub host_name: String,
    /// Serverinfo with the native read merged in (`hosts::merge_native`).
    pub info: ServerInfo,
    /// The native read, merged into the serverinfo a resume reads again.
    pub native: Option<NativeCapabilities>,
    pub app: App,
    /// Whether `app` is an entry of the PC's list; a resume of a game it does not list is not.
    pub listed: bool,
    pub resume: bool,
    /// The monitor of the PC the stream starts on (`nightjar_policy::launch_monitor::sent`), None
    /// for the PC's own choice. A reconnect names it again.
    pub launch_monitor: Option<String>,
    /// Starts the game or resumes it, as the PC says at the start: `resume` is only what was known
    /// before. A split screen side's start, which asks for the game and not for a running one.
    pub start_or_resume: bool,
    /// Also true for a manual monitor or input-only reconnect, which has neither
    /// an app to resume nor an automatic recovery budget.
    pub reconnecting: bool,
    /// Reconnects clone this plan. A new launch starts with its own notice.
    pub pyrowave_fallback_shown: bool,
    /// As above, for the 4:4:4 the player chose and this stream goes without.
    pub full_color_lost_shown: bool,
    /// The whole video packet size the session being resumed asked the PC for, encryption header
    /// included (0 when none is known): a reconnect carries it into the resume, which probes
    /// nothing while the old session may run. It is the launch's request, never the ANNOUNCE's
    /// reduced size, so three reconnects keep the same packets.
    pub negotiated_packet_size: u32,
    /// This resume joins the game the PC runs although the PC reports no game of this device's: the
    /// user chose Stream here too. `/resume` starts nothing, so a closed game stays closed.
    /// Only that start: a reconnect of it checks as any other (`rejoin`).
    pub join: bool,
    /// The user joined this game when the stream began, however often it reconnected since: only
    /// joining it again leads back, as the PC names the game to its owner alone.
    pub joined: bool,
    /// Input-only on a PC without its own mode: an ordinary small stream, shown and played nowhere.
    pub small_stream_input_only: bool,
    /// A one-way audio session carries neither a picture nor input.
    pub audio_only: Option<AudioOnly>,
    pub settings: Settings,
    /// iPhone and iPad: the automatic resolution is the space above the on-screen controls, and a
    /// turn or fold scales the picture instead of asking for another size. Once the controls leave,
    /// the stream asks for the whole screen (`Streaming::follow_controls`).
    pub above_pad: bool,
    pub identity: Arc<ClientIdentity>,
    pub display: Display,
    pub hardware: Hardware,
    /// Keeps `hardware`'s device alive for the launch and its decoder ([`media::DeviceRef`]).
    pub device: crate::media::DeviceRef,
    /// VAAPI pictures go to the renderer as DMA-BUFs (`crate::dmabuf`), not through memory.
    pub dmabuf: bool,
    /// Pictures go straight onto a display plane (`kms_scanout`): VAAPI exports them as DMA-BUFs
    /// in 10-bit too, since no renderer has to import them.
    pub kms_planes: bool,
    /// Whether SDL's active renderer is `"metal"` (required for macOS direct VideoToolbox).
    pub metal_renderer: bool,
    /// Whether SDL's active renderer is `"gpu"` (macOS direct VideoToolbox 4:4:4's
    /// plane-shader presenter runs there; the renderer a 4:4:4 stream is given).
    pub gpu_renderer: bool,
    /// The renderer's Direct3D 11 device when PyroWave decodes on the GPU (`pyrowave_decoder`).
    pub gpu_decoder: Option<pipeline::GpuDevice>,
    pub packed_modes: u8,
    /// Why the stream starts without 4:4:4 that was asked for (`sharp_color::without_444`).
    pub without_444: Option<String>,
    /// The 4:4:4 and 10-bit formats this device decodes and draws, and why the others are not
    /// (`color_probe::probe`); `(0, "")` when neither setting asks for them.
    pub color_decodable: (u32, String),
    /// The plain HEVC and AV1 formats (and Main10) the stream's decoder decodes, and by which
    /// backend (`color_probe::probe_base`).
    pub base_decodable: color_probe::Base,
    pub pacing: PacingMode,
    pub vrr: bool,
    pub gamepad_mask: u32,
    /// Controller hardware at launch, without any SDL or HID handles.
    pub launch_controllers: crate::gamepad::LaunchControllers,
    /// The settings layer that made the "Controllers" choice, for the start's notice when it is Off.
    pub controllers_from: crate::app_types::ControllersFrom,
    pub microphone_muted: bool,
    /// The most this stream may use, 0 for no limit (`config::Profiles::bitrate_limit`).
    pub bitrate_limit_kbps: u32,
    /// The internet connection. The route to the host decides the link speed and wireless hints
    /// and the pace calibration instead; this is the fallback when that lookup tells nothing.
    pub network: crate::network::Network,
    pub pace: Option<crate::config::PaceCalibration>,
    pub host_link_mbps: u32,
    pub recovery: Option<recovery::Backoff>,
    /// An earlier connection of this automatic reconnect chain showed video: a reconnect that has
    /// no picture yet when it drops again still reconnects ([`Streaming::video_started`]).
    pub video_shown: bool,
    /// The user confirmed closing the running app for this launch (`rlConfirmReplace`).
    pub confirm_replace: bool,
    /// Present only on the replacement question or its explicit Pause and play answer.
    pub pause_and_play: Option<nightjar_policy::quick_suspend::PauseOffer>,
    /// The display's luminance for hosts other than Rubylight (`sdl::launch_luminance`).
    pub display_luminance: Option<nightjar_core::http::DisplayLuminance>,
    /// Per-display HDR calibration volume (`rlHdrMinMillinits`, `rlHdrPeakNits`, `rlHdrMaxFallNits`),
    /// sent when the host advertises `Feature::HdrCalibration` and used for `DisplayCaps` (0x5531).
    pub hdr_calibration: Option<nightjar_policy::hdr_calibration::HdrCalibrationVolume>,
    /// Per-display 3D LUT calibration store (`color-luts.json`).
    pub color_lut_store: nightjar_policy::color_lut::ColorLutStore,
    /// Directory containing immutable `<file_id>.njlut` binary 3D LUT assets.
    pub lut_assets_dir: std::path::PathBuf,
    /// Active display matcher ID at launch time (`DisplayMatcher::id`).
    pub display_id: String,
    /// Active human-readable display name at launch time (`DisplayMatcher::name`).
    pub display_name: String,
    /// The player set the bitrate in the stream menu: `settings` start at it with automatic
    /// bitrate off, and automatic quality does not turn automatic bitrate on for itself
    /// ([`Streaming::keep_manual_bitrate`]). Holds the settings' bitrate from before, which
    /// turning automatic bitrate on again restores.
    pub bitrate_before_manual: Option<u32>,
    /// An automatic reconnect's starting point for automatic bitrate: the rate it had cut to
    /// ([`reconnect_bitrate_start`]), below the stream's start bitrate it may climb back to. The
    /// client-hint controller starts from it the same way when it owned the rate.
    pub resume_bitrate_kbps: Option<u32>,
    /// An automatic reconnect's starting point for automatic quality: the step it had reached,
    /// below the stream's own mode it may climb back to.
    pub resume_quality: Option<Reconfigure>,
    /// The desktop-only start and end commands for this stream, shared across reconnects and
    /// automatic retries of the same start, and across split screen sides with the same layer
    /// and text.
    pub client_commands: Arc<crate::client_commands::ClientCommandSide>,
    /// The USB devices plugged in here that come along, brought to the PC before the launch.
    pub usb: crate::usb::Along,
}

/// What the Control Center says under a bitrate the player set ([`Streaming::start_bitrate`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartBitrate {
    /// The next stream starts with another one; this one can be kept.
    Offered,
    /// The next stream starts with it, in kbps.
    Kept(u32),
}

/// The direction of a pictureless, audio-only session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioOnly {
    Microphone,
    Speakers,
}

impl LaunchPlan {
    /// Turn off native decoding for the next start. Both kinds of reconnect clone this plan.
    /// Keep the choice out of MenuSettings so it cannot override another game's decoder.
    pub fn turn_off_native(
        &mut self,
        live: &mut Settings,
        pc: Option<&mut HostRecord>,
        profiles: &mut crate::config::Profiles,
        main: &mut Settings,
    ) -> Option<crate::config::DecoderOverrideFile> {
        let profile = self
            .profile_id
            .and_then(|id| profiles.entries.iter_mut().find(|p| p.id == id));
        live.native_decoding = crate::config::NativeDecoding::Off;
        self.settings.native_decoding = live.native_decoding;
        crate::config::turn_off_native((&self.app.uuid, self.app.id), pc, profile, main)
    }

    /// Turn an ordinary resume into the one simpler playback attempt for this stream.
    /// Never change a saved choice, the requested codec, or a bitrate set in the menu.
    pub fn recover_video(mut self, restore_trial: impl FnOnce(&mut Self) -> bool) -> Option<Self> {
        let budget = self.recovery.as_ref()?;
        if !self.resume || self.start_or_resume || !budget.allows_attempt(recovery::now_ms()) {
            return None;
        }
        let settings = &self.settings;
        let (width, height, fps, _) = super::stream_mode(settings, self.display);
        let native = settings.width == 0 || settings.height == 0;
        let [w, h, rate] = nightjar_policy::recovery::video_retry(
            settings.auto_reconnect,
            budget.video_tried(),
            self.role() == AppRole::Stream && !self.join && !self.joined && !settings.dual_screen,
            settings.codec.is_pyrowave(),
            [
                if native { width } else { 0 },
                if native { height } else { 0 },
                if settings.fps == 0 { fps } else { 0 },
            ],
        )?;
        let restored = restore_trial(&mut self);
        self.recovery.as_mut()?.note_video_retry(restored);
        let settings = &mut self.settings;
        if w != 0 && h != 0 {
            (settings.width, settings.height) = (w, h);
        }
        if rate != 0 && settings.fps == 0 {
            settings.fps = rate;
        }
        settings.hdr = false;
        settings.sdr_10bit = false;
        settings.prefer_yuv444 = false;
        settings.native_decoding = crate::config::NativeDecoding::Off;
        settings.vrr = false;
        settings.frame_generation = FrameGeneration::Off;
        settings.frame_warp = false;
        settings.motion_cover = false;
        settings.upscaling = crate::config::Upscaling::Bilinear;
        self.vrr = false;
        self.packed_modes = 0;
        self.resume_quality = None;
        Some(self)
    }

    pub(super) fn role(&self) -> AppRole {
        if self.audio_only.is_some() {
            AppRole::InputOnly
        } else {
            self.app.role(self.small_stream_input_only)
        }
    }

    pub fn mic_only(&self) -> bool {
        self.audio_only == Some(AudioOnly::Microphone)
    }

    pub fn speakers_only(&self) -> bool {
        self.audio_only == Some(AudioOnly::Speakers)
    }

    /// A reconnect may be the first time this stream loses PyroWave.
    pub fn pyrowave_notice<'a>(&mut self, fallback: Option<&'a str>) -> Option<&'a str> {
        let text = fallback?;
        if self.pyrowave_fallback_shown || !self.settings.codec.is_pyrowave() {
            return None;
        }
        self.pyrowave_fallback_shown = true;
        Some(text)
    }

    /// The 4:4:4 the player chose is not in this stream: once per stream, reconnects included.
    pub fn full_color_lost_notice(&mut self, lost: Option<String>) -> Option<String> {
        let text = lost.filter(|_| !self.full_color_lost_shown)?;
        self.full_color_lost_shown = true;
        Some(text)
    }

    /// Resolve only the game now identified by the PC. A Resume may learn it on the connecting
    /// thread, and a controller plugged in later still needs this game's remaps.
    pub fn controller_layers(&self) -> crate::controller_layers::MappingLayers {
        if !self.settings.controllers {
            return Default::default();
        }
        self.record.stream_layers(&self.app, Some(&self.info))
    }

    /// How long the engine waits for the PC's first video
    /// ([`nightjar_policy::launch::first_video_wait_ms`]).
    pub fn first_video_wait(&self) -> Duration {
        let keeps_why = self.info.capabilities.keeps_failure_reason();
        let ms = nightjar_policy::launch::first_video_wait_ms(keeps_why, self.recovery.is_some());
        Duration::from_millis(ms.into())
    }

    /// The HTTP port the PC names itself, which its stream's ports are counted from: a router may
    /// forward another one to it.
    pub fn http_port(&self) -> u16 {
        [self.info.external_port, self.record.http_port]
            .into_iter()
            .find(|port| *port != 0)
            .unwrap_or(nightjar_core::http::DEFAULT_HTTP_PORT)
    }

    /// The Control Center's row under a bitrate the player set: whether the next stream starts with
    /// it, or None without one. None too while the PC runs another one (`applied_kbps`: the Stream
    /// Doctor's trial), and where a start would not take it: a limit for mobile data lowers it, or
    /// the settings hold another codec's bitrate.
    pub fn start_bitrate(&self, applied_kbps: i32, pyrowave: bool) -> Option<StartBitrate> {
        let starts_with = self.bitrate_before_manual?;
        let set = self.settings.bitrate_kbps;
        let mobile = self.network.cellular || self.network.metered;
        if (mobile && self.bitrate_limit_kbps > 0)
            || i32::try_from(set) != Ok(applied_kbps)
            || pyrowave != self.settings.codec.is_pyrowave()
        {
            return None;
        }
        Some(if starts_with == set {
            StartBitrate::Kept(set)
        } else {
            StartBitrate::Offered
        })
    }
}

/// Optional host platform and version metadata gathered from Native API `/capabilities`
/// (with `ServerInfo::app_version` as fallback for older or third-party hosts).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostDiagnostics {
    pub version: Option<String>,
    pub os: Option<String>,
    pub gpu: Option<String>,
    pub gpu_driver: Option<String>,
    pub git_commit: Option<String>,
}

/// The stream's negotiated shape.
#[derive(Clone, Debug)]
pub struct Facts {
    pub role: AppRole,
    /// The PC takes only controllers from this stream: mouse and keyboard stay this device's.
    pub controllers_only: bool,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    pub bitrate_kbps: i32,
    /// Nobody chose a bitrate, and the network is metered: the stream started below its default.
    pub bitrate_lowered: bool,
    /// The whole video packet size this launch asked the PC for, encryption header included: what
    /// an automatic reconnect carries. Not the ANNOUNCE's size, which has the 32-byte header taken
    /// off already and would lose another 32 on every reconnect.
    pub packet_size: i32,
    pub format: u32,
    pub host_timing: bool,
    /// The host says when it lowers the video bitrate because of the network (0x5538).
    pub link_notice: bool,
    /// The host reports its pipeline frame rates (0x553D).
    pub pipeline_rates: bool,
    /// The host pauses and resumes the game on request (Quick Suspend, 0x554B).
    pub quick_suspend: bool,
    /// The host follows the game's start for a launch curtain (0x5548), as this launch asked.
    pub launch_curtain: bool,
    pub guests_changed: bool,
    /// The host says which of Steam's games runs (0x555D), as this launch asked.
    pub running_game: bool,
    pub clock_sync: bool,
    /// Negotiated capture-start video header extension (`x-ss-video.captureTiming:1` /
    /// `x-ml-video.captureTiming:1`) for Vibepollo & Rubylight capture-to-display latency.
    pub capture_timing: bool,
    pub display_caps: bool,
    pub cursor_shapes: bool,
    /// The host streams unreliable cursor positions (0x5542) when asked via v2 0x5540. Without
    /// `cursor_shapes` it sends nothing else, and its cursor stays in the video (a Mac).
    pub cursor_position: bool,
    /// The host says when one of its text fields takes or loses focus (0x553B), once asked.
    pub text_input: bool,
    /// The controller slots this host takes: four on GFE's GameStream, 16 on Sunshine and its
    /// forks ([`nightjar_core::input::InputQueue::max_controllers`]). Controllers past it are not
    /// announced and say so once (`Gamepads::set_limit`).
    pub controller_limit: u8,
    /// The host takes this device's keyboard layout (0x553E).
    pub keyboard_layout: bool,
    pub clipboard: bool,
    /// The PC offered clipboard sync (0x5508) to a launch that asked.
    pub clipboard_sync: bool,
    /// The PC takes and gives PNG images on its clipboard (Experimental).
    pub image_clipboard: bool,
    pub server_commands: Vec<String>,
    pub runtime_bitrate: bool,
    pub reconfigure: bool,
    /// The host takes mid-stream bitrate and rate changes (0x553C).
    pub rate_change: bool,
    /// The host offers Stream DVR and listed 0x554A: the menu's Save clip and recording.
    pub stream_dvr: bool,
    /// The host offers Couch Party Audio (`Feature::PartyAudio`) on this stream.
    pub party_audio: bool,
    /// The host listed `0x554C` in DESCRIBE for live Party Audio control sync.
    pub party_audio_control: bool,
    /// Who places this stream's sound around the player (Spatial sound).
    pub spatial_sound: super::spatial_sound::Start,
    /// Whether the PC takes USB devices from this device, and what it is waiting for if not.
    pub usb: crate::usb::Offer,
    pub touch: bool,
    pub phase_lock: bool,
    /// PyroWave decodes blocks while a frame arrives (`Settings::early_decode`, or the
    /// `NIGHTJAR_EARLY_DECODE` override) on this stream.
    pub early_decode: bool,
    /// Early decode was asked for on a PyroWave stream but the host sent no records, so the
    /// frames arrive whole; the overlay and the log say so.
    pub early_without_records: bool,
    /// HDR was asked for and the stream has none: what to tell the player, once per PC
    /// (`hdr_lost_notice`).
    pub hdr_lost: Option<String>,
    /// What a packed 4:4:4 HDR stream asked of HDR10+, for the statistics overlay.
    pub packed_hdr10_plus: super::packed444::tone::Hdr10Plus,
    /// What "Prefer YUV 4:4:4" and "10-bit color (SDR)" came to, told once the stream starts.
    pub color_notice: Option<String>,
    /// PyroWave was chosen and the stream runs another codec: what to tell the player once per stream.
    pub pyrowave_fallback: Option<String>,
    /// PyroWave is about to start on a link this mode's rate cannot fit: what to tell the player
    /// before the first picture, without stopping the stream (`pyrowave_link_notice`).
    pub pyrowave_link: Option<String>,
    /// PyroWave's bitrate is below the level where the project's test scenes kept detail: what to
    /// tell the player at the start, as the host's own warning does.
    pub pyrowave_minimum: Option<String>,
    /// Jumbo video packets were asked for but did not pass the pre-flight or the PC's offer, so
    /// the stream uses normal packets: what to tell the player.
    pub jumbo_fallback: Option<String>,
    /// Jumbo video packets were not tested, because they passed on this network before.
    pub jumbo_untested: bool,
    /// The chosen codec isn't decoded here and the stream runs another (`codec_fallback`): what
    /// to tell the player.
    pub codec_fallback: Option<String>,
    pub app_name: String,
    pub host_name: String,
    /// Host operating system from `/serverinfo`'s `<HostPlatform>` (`Unknown` when omitted).
    pub host_platform: nightjar_core::http::HostPlatform,
    /// Host version, OS, GPU, and driver metadata when advertised by the host.
    pub host_diagnostics: HostDiagnostics,
    /// Frame Warp's state, shared with the session, while the PC offered it to a stream with the
    /// setting on, or motion cover's, which draws through it (`connect::frame_warp_for`).
    pub frame_warp: Option<Arc<nightjar_core::frame_warp::FrameWarp>>,
    /// Why a played stream with the setting on runs without Frame Warp: the PC does not offer
    /// it, or its streaming app needs updating (`Refusal::None` otherwise).
    pub frame_warp_refused: super::frame_warp_v2::Refusal,
    /// The route to the host is Wi-Fi, for Stream Doctor Wi-Fi keep-awake offers and advice.
    pub wireless: bool,
    /// Host negotiated Wi-Fi radio keep-awake (`a=x-rl-video[0].wifiKeepAwake`) at launch.
    pub wifi_keepawake_active: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub wlan_streaming: bool,
}

impl Facts {
    /// Whether Alt+F4 is the game's: not where the keyboard stays this device's.
    pub fn keeps_alt_f4(&self) -> bool {
        !self.controllers_only
    }
}

/// Why a stream ended.
pub enum Exit {
    /// The user left (combo, controller combo, overlay button).
    User,
    /// The window was closed: leave Nightjar too.
    CloseWindow,
    Reconnect,
    Terminated(i32),
    /// The host ended it or the connection failed; Some carries the message.
    Ended(Option<String>),
    /// A confirmed local playback failure, after the decoder's in-place retries.
    DecoderFailed(String),
    /// A lost network came back where the connection cannot carry on: reconnect at once.
    NetworkReturned,
    /// The render device was lost mid-stream; Windows recovers it and reconnects.
    RenderDeviceLost(String),
}

impl Exit {
    /// Whether the stream reconnects on its own after this exit. Only once its video started
    /// (`video_started`, [`recovery::recovers_termination`]): a stream that never showed a picture
    /// failed to start, and its error shows at once instead of after a minute of retries.
    pub fn retryable(&self, video_started: bool) -> bool {
        match self {
            Self::NetworkReturned => video_started,
            Self::RenderDeviceLost(_) => cfg!(any(windows, target_os = "linux")) && video_started,
            Self::Terminated(code) => recovery::recovers_termination(*code, video_started),
            _ => false,
        }
    }
}

/// The last statistics tick. Translated Debug rows are built only while visible.
#[derive(Default, Clone)]
pub struct Overlay {
    /// Debug: every line.
    pub lines: Vec<nightjar_desktop_config::performance::Reading>,
    pub statistics: Vec<(String, String)>,
    pub compact: overlay::Compact,
    /// Micro: the Compact line's numbers without their labels.
    pub micro: overlay::Compact,
    /// The host's lowered-bitrate notice, under the Compact line.
    pub notice: Option<String>,
}

/// How the shortcut sheet was opened, which is where Escape or B goes from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    /// From the stream controls: back to them.
    FromMenu,
    /// By its chord over the game: back to the game.
    FromChord,
}

/// What Ctrl+Alt+Shift+H does from where the stream is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetChord {
    /// The sheet opens, over the controls (closing the Session page first) or over the game.
    Open(Sheet),
    /// The sheet was open: it and the controls close.
    Close,
    /// End or Close game runs on the Session page, which stays for its answer.
    Stay,
}

/// The chord's step for the menu's state; `session_page` is whether the Session page is open and
/// busy. The sheet draws only without the Session page, so the chord there leaves the page for it.
pub fn sheet_chord(
    menu_visible: bool,
    sheet: Option<Sheet>,
    session_page: Option<bool>,
) -> SheetChord {
    if !menu_visible {
        return SheetChord::Open(Sheet::FromChord);
    }
    match (session_page, sheet) {
        (Some(true), _) => SheetChord::Stay,
        (Some(false), _) | (None, None) => SheetChord::Open(Sheet::FromMenu),
        (None, Some(_)) => SheetChord::Close,
    }
}

/// What the main loop should do next.
pub enum Wait {
    Now,
    For(Duration),
}

const TEARDOWN_PENDING: u8 = 0;
const TEARDOWN_CLEAN: u8 = 1;
const TEARDOWN_ABANDONED: u8 = 2;

enum TeardownState {
    None,
    Running {
        handle: std::thread::JoinHandle<bool>,
        /// Positively published (`Release`) by the worker after `work()` returns: `PENDING` until
        /// completion, `CLEAN` only when every inner worker stopped cleanly, `ABANDONED` when a
        /// wedged thread had to be abandoned. Pruning checks `Acquire == TEARDOWN_CLEAN` so
        /// `JoinHandle::is_finished()` never races with abandonment publication on weak memory
        /// orderings.
        outcome: Arc<AtomicU8>,
    },
    /// A teardown thread could not be spawned (so the session was leaked live) or `Session::stop_checked`
    /// abandoned a wedged video thread past its deadline. The GPU device may still be borrowed until
    /// process exit, so this handle never reports `finished` or joins cleanly.
    Abandoned,
}

/// A session's stop on a thread of its own, with the handle that lets an owner wait for it where
/// it must: before the renderer it decodes on goes, or before the next launch's HTTP request. Every
/// drop is a choice, so the handle is handed to the app and never silently detached.
#[must_use = "a dropped teardown is a session still stopping on the renderer's device"]
pub struct Teardown(TeardownState, Refused);

/// Whether this teardown already kept a stream from starting.
struct Refused(bool);

impl Teardown {
    pub fn none() -> Self {
        Self(TeardownState::None, Refused(false))
    }

    /// A permanently unfinished teardown: a live worker/decoder thread was abandoned or leaked and
    /// may still hold the renderer's GPU device until process exit.
    pub fn abandoned() -> Self {
        Self(TeardownState::Abandoned, Refused(false))
    }

    /// Keeps a stream from starting because this one still ends, and says whether waiting can
    /// still help: not once it kept an earlier start waiting too, or left a thread behind.
    pub(in crate::stream) fn refuse_start(&mut self) -> bool {
        let refused_before = std::mem::replace(&mut self.1.0, true);
        !refused_before && !self.is_abandoned()
    }

    /// Whether this teardown is already known to have permanently abandoned/leaked a live worker.
    pub fn is_abandoned(&self) -> bool {
        match &self.0 {
            TeardownState::None => false,
            TeardownState::Abandoned => true,
            TeardownState::Running { outcome, .. } => {
                outcome.load(Ordering::Acquire) == TEARDOWN_ABANDONED
            }
        }
    }

    /// Whether the teardown thread has ended cleanly (a handle that was never started counts as
    /// ended; an abandoned, panicked, or spawn-failed teardown never prunes without joining).
    pub fn finished(&self) -> bool {
        match &self.0 {
            TeardownState::None => true,
            TeardownState::Abandoned => false,
            TeardownState::Running { handle, outcome } => {
                handle.is_finished() && outcome.load(Ordering::Acquire) == TEARDOWN_CLEAN
            }
        }
    }

    /// Waits for the work to end cleanly, at most until `deadline`; true once it has (or there was
    /// none). A teardown thread that panicked without abandoning a decoder is finished too, and
    /// logged. One still running at the deadline, or one that abandoned/leaked a decoder thread,
    /// keeps its handle/state and returns `false` so the renderer's GPU device is never destroyed
    /// underneath it.
    pub fn join_until(&mut self, deadline: Instant) -> bool {
        match std::mem::replace(&mut self.0, TeardownState::None) {
            TeardownState::None => true,
            TeardownState::Abandoned => {
                self.0 = TeardownState::Abandoned;
                false
            }
            TeardownState::Running { handle, outcome } => {
                while !handle.is_finished() {
                    if Instant::now() >= deadline {
                        self.0 = TeardownState::Running { handle, outcome };
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                match handle.join() {
                    Ok(true) if outcome.load(Ordering::Acquire) == TEARDOWN_CLEAN => true,
                    Ok(_) => {
                        eprintln!(
                            "nightjar: SEVERE: a stream teardown abandoned a wedged video or sound thread; \
                             keeping the GPU device alive until process exit"
                        );
                        self.0 = TeardownState::Abandoned;
                        false
                    }
                    Err(_) => {
                        eprintln!("nightjar: a stream's teardown thread panicked");
                        if outcome.load(Ordering::Acquire) == TEARDOWN_ABANDONED {
                            self.0 = TeardownState::Abandoned;
                            false
                        } else {
                            true
                        }
                    }
                }
            }
        }
    }
}

/// Runs `work` on a thread of its own, for teardown that may block on a socket, a decoder or an
/// audio device. The UI thread does not wait for it; a [`Teardown`] owner does where it must.
pub fn spawn_background(work: impl FnOnce() + Send + 'static) -> Teardown {
    spawn_background_checked(move || {
        work();
        true
    })
}

/// Like [`spawn_background`], but `work` returns `true` only when every inner worker thread
/// stopped cleanly (`false` marks the [`Teardown`] permanently abandoned).
pub fn spawn_background_checked(work: impl FnOnce() -> bool + Send + 'static) -> Teardown {
    // Held in an `Arc` slot so a failed spawn can reclaim the work: `Builder::spawn`
    // consumes and drops its closure without running it when the thread cannot start,
    // and dropping the closure would drop `work` (and with it the session) here.
    let work = Arc::new(Mutex::new(Some(work)));
    let taken = work.clone();
    let outcome = Arc::new(AtomicU8::new(TEARDOWN_PENDING));
    let worker_outcome = outcome.clone();
    let spawned = std::thread::Builder::new()
        .name("nightjar teardown".into())
        .spawn(move || {
            let work = taken
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            let clean = match work {
                Some(work) => work(),
                None => true,
            };
            worker_outcome.store(
                if clean {
                    TEARDOWN_CLEAN
                } else {
                    TEARDOWN_ABANDONED
                },
                Ordering::Release,
            );
            clean
        });
    match spawned {
        Ok(handle) => Teardown(TeardownState::Running { handle, outcome }, Refused(false)),
        Err(e) => {
            // Never let `work` drop here: it owns the session, and dropping it would run
            // the whole stop on this (UI) thread. Leak it instead — the session ends with
            // the process — and return `Teardown::abandoned()` so renderer recovery/switching
            // refuses to destroy the GPU device underneath the leaked session.
            eprintln!(
                "nightjar: SEVERE: the teardown thread cannot start: {e}; leaking the \
                 session it owns instead of stopping it on the UI thread — restart \
                 Nightjar so the wedged session ends with the process"
            );
            let work = work
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(work) = work {
                std::mem::forget(work);
            }
            Teardown::abandoned()
        }
    }
}

/// Stops a stream on a reaper thread (`spawn_background_checked`), for a session that is not
/// `finish`ed. Propagates video-thread abandonment so the renderer's GPU device stays safe.
pub fn reap_session(session: Session) -> Teardown {
    spawn_background_checked(move || session.stop_checked())
}

/// Drops the teardowns that have ended and says whether any is still stopping: the renderer, its
/// GPU device and a launch may not go while one is.
pub fn prune_teardowns(teardowns: &mut Vec<Teardown>) -> bool {
    teardowns.retain(|teardown| !teardown.finished());
    !teardowns.is_empty()
}

/// The file Settings → Advanced → Export latency CSV saves, in the statistics folder.
pub const LATENCY_CSV: &str = "nightjar-latency.csv";

/// The once-a-second measurements as CSV, with their header.
pub(super) fn statistics_csv(rows: &VecDeque<String>) -> String {
    let mut csv = String::from(
        "elapsed_ms,received_fps,decoded_fps,shown_fps,loss_percent,rtt_ms,decode_ms,render_ms,host_to_network_ms,latency_ms,bitrate_kbps\n",
    );
    for row in rows {
        csv.push_str(row);
    }
    csv
}

/// What the stream menu says when the PC's image clipboard refused or failed (`send`: this
/// device's image to the PC).
pub(super) fn image_error(error: nightjar_core::http::ImageClipboardError, send: bool) -> String {
    use nightjar_core::http::ImageClipboardError as E;
    match error {
        E::TooLarge(why) => trf(MSG_IMAGE_TOO_LARGE, &[&why]),
        E::NotPng(why) if send => trf(MSG_LOCAL_NOT_PNG, &[&why]),
        E::NotPng(why) => trf(MSG_HOST_NOT_PNG, &[&why]),
        E::Unsupported if send => tr(MSG_HOST_UNREADABLE_IMAGE).to_owned(),
        E::Unsupported => tr(MSG_HOST_UNCONVERTIBLE_IMAGE).to_owned(),
        E::Forbidden => tr(MSG_IMAGE_CLIPBOARD_FORBIDDEN).to_owned(),
        E::Host(e) => trf(MSG_IMAGE_CLIPBOARD_NO_ANSWER, &[&e]),
    }
}

/// Whether something automatic owns the bitrate, so the doctor's trial stays out of its way:
/// the PC's adaptive bitrate, automatic quality, or the client-hint controller over 0x553C.
pub(super) fn bitrate_automatic(
    adaptive_bitrate: bool,
    quality_mode: QualityMode,
    rate_change: Option<&rate_change::RateChange>,
) -> bool {
    adaptive_bitrate
        || quality_mode != QualityMode::Off
        || rate_change.is_some_and(|rates| rates.hint_active())
}

/// Why a shortcut cannot go to the PC now, as its toast says it; `None` sends it. A shortcut
/// picked while the window had lost focus used to vanish without a word.
pub(super) fn shortcut_refusal(
    ready: bool,
    system_keys: bool,
    keys: &[String],
) -> Option<&'static str> {
    if !ready {
        return Some(MSG_SHORTCUT_NOT_TAKING_INPUT);
    }
    if !system_keys
        && keys
            .iter()
            .any(|key| matches!(crate::shortcuts::key_code(key), Some(0x5B | 0x5C)))
    {
        return Some(MSG_SHORTCUT_NEEDS_SYSTEM_KEYS);
    }
    None
}

/// The overlay values a stream changed: whether it shows, its mode and its corner. `None` for
/// one the user left alone.
pub type OverlayChange = (Option<bool>, Option<OverlayMode>, Option<OverlayCorner>);

/// What differs between the overlay the settings keep and the one on the stream; `None` when
/// nothing does.
pub(super) fn overlay_change(
    kept: (bool, OverlayMode, OverlayCorner),
    now: (bool, OverlayMode, OverlayCorner),
) -> Option<OverlayChange> {
    (now != kept).then(|| {
        (
            (now.0 != kept.0).then_some(now.0),
            (now.1 != kept.1).then_some(now.1),
            (now.2 != kept.2).then_some(now.2),
        )
    })
}

/// The settings the stream menu changes for good, besides the overlay's: the ones Android's menu
/// saves too (`GameTouchInput`, `GameVideoOutput.setVideoScaling`, `GameHostActions`), the groups
/// of keys chosen in the PC keyboard's header, and frame generation with the pacing it needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuSettings {
    touch_mode: nightjar_policy::touch_modes::TouchMode,
    onscreen_controls: bool,
    controls_below: bool,
    audio_haptics: bool,
    video_scaling: VideoScaling,
    pc_keyboard_function_keys: bool,
    pc_keyboard_number_row: bool,
    pc_keyboard_navigation_keys: bool,
    external_display: bool,
    frame_generation: FrameGeneration,
    frame_pacing: FramePacing,
    vsync: bool,
}

impl MenuSettings {
    pub fn of(settings: &Settings) -> Self {
        Self {
            touch_mode: settings.touch_mode,
            onscreen_controls: settings.show_onscreen_controls,
            controls_below: settings.osc_below,
            audio_haptics: settings.audio_haptics,
            video_scaling: settings.video_scaling,
            pc_keyboard_function_keys: settings.pc_keyboard_function_keys,
            pc_keyboard_number_row: settings.pc_keyboard_number_row,
            pc_keyboard_navigation_keys: settings.pc_keyboard_navigation_keys,
            external_display: settings.external_display,
            frame_generation: settings.frame_generation,
            frame_pacing: settings.frame_pacing,
            vsync: settings.vsync,
        }
    }

    pub fn apply(self, settings: &mut Settings) {
        settings.touch_mode = self.touch_mode;
        settings.show_onscreen_controls = self.onscreen_controls;
        settings.osc_below = self.controls_below;
        settings.audio_haptics = self.audio_haptics;
        settings.video_scaling = self.video_scaling;
        settings.pc_keyboard_function_keys = self.pc_keyboard_function_keys;
        settings.pc_keyboard_number_row = self.pc_keyboard_number_row;
        settings.pc_keyboard_navigation_keys = self.pc_keyboard_navigation_keys;
        settings.external_display = self.external_display;
        settings.frame_generation = self.frame_generation;
        settings.frame_pacing = self.frame_pacing;
        settings.vsync = self.vsync;
    }

    /// Writes what differs from `kept` into `settings`, and only that: the other values may be this
    /// PC's, game's or profile's own.
    pub(super) fn store_changes(self, kept: Self, settings: &mut Settings) {
        if self.touch_mode != kept.touch_mode {
            settings.touch_mode = self.touch_mode;
        }
        if self.onscreen_controls != kept.onscreen_controls {
            settings.show_onscreen_controls = self.onscreen_controls;
        }
        if self.controls_below != kept.controls_below {
            settings.osc_below = self.controls_below;
        }
        if self.audio_haptics != kept.audio_haptics {
            settings.audio_haptics = self.audio_haptics;
        }
        if self.video_scaling != kept.video_scaling {
            settings.video_scaling = self.video_scaling;
        }
        if self.pc_keyboard_function_keys != kept.pc_keyboard_function_keys {
            settings.pc_keyboard_function_keys = self.pc_keyboard_function_keys;
        }
        if self.pc_keyboard_number_row != kept.pc_keyboard_number_row {
            settings.pc_keyboard_number_row = self.pc_keyboard_number_row;
        }
        if self.pc_keyboard_navigation_keys != kept.pc_keyboard_navigation_keys {
            settings.pc_keyboard_navigation_keys = self.pc_keyboard_navigation_keys;
        }
        if self.external_display != kept.external_display {
            settings.external_display = self.external_display;
        }
        if self.frame_generation != kept.frame_generation {
            settings.frame_generation = self.frame_generation;
        }
        if self.frame_pacing != kept.frame_pacing {
            settings.frame_pacing = self.frame_pacing;
        }
        if self.vsync != kept.vsync {
            settings.vsync = self.vsync;
        }
    }
}

/// The notice `text` makes beside `showing` (its text and age): below it while it still shows,
/// once only, else alone.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn joined_toast(showing: Option<(&str, Duration)>, text: &str) -> String {
    match showing {
        Some((shown, age)) if age <= notice_shown(shown) && !shown.is_empty() => {
            if shown.lines().any(|line| line == text) {
                shown.to_owned()
            } else {
                format!("{shown}\n{text}")
            }
        }
        _ => text.to_owned(),
    }
}

/// Builds a TLS-pinned [`HostClient`] from a [`HostRecord`] for stream workers.
pub fn host_client_for(
    identity: &Arc<ClientIdentity>,
    record: &crate::config::HostRecord,
    address: &str,
) -> Result<nightjar_core::http::HostClient, String> {
    let port = if record.http_port == 0 {
        nightjar_core::http::DEFAULT_HTTP_PORT
    } else {
        record.http_port
    };
    let mut client = nightjar_core::http::HostClient::new(address, port, identity.clone())
        .map_err(|e| e.to_string())?
        .with_device_name(crate::hosts_types::device_name());
    if crate::second_screen::this_process() {
        client = client.with_second_screen();
    }
    if record.https_port != 0 {
        client = client.with_https_port(record.https_port);
    }
    if let Some(pem) = &record.server_certificate {
        client = client
            .with_server_certificate_pem(pem)
            .map_err(|e| e.to_string())?;
    }
    Ok(client)
}
