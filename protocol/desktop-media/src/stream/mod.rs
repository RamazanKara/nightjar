//! A stream: launching or resuming the app over HTTPS, starting the session on a worker
//! thread, then on the UI thread showing pictures, playing nothing (audio has its own
//! thread), sending keyboard, mouse and controller input, and drawing the overlay.
//!
//! Input handling follows moonlight-qt's SdlInputHandler (GPL-3.0, Cameron Gutman and
//! contributors): positional keys, the Ctrl+Alt+Shift combos, raising every key when focus
//! is lost, relative capture with absolute fallback.

mod assist;
mod automatic_mouse;
mod bitrate;
pub mod color_probe;
mod cursor;
pub mod direct_motion;
pub mod doctor;
pub mod doctor_v2;
pub mod dvr;
pub mod finger_taps;
mod gateway;
mod hlg;
pub mod host_abr;
pub mod late_input;
#[cfg(any(target_os = "macos", test))]
mod mac_window;
mod menu_turn;
mod mic_dsp;
mod microphone;
mod mouse_mode;
pub mod overlay;
pub mod packed444;
pub mod pipeline;
mod playout;
pub mod present;
mod quality;
mod rate_change;
pub(crate) mod recovery;
pub mod sound_memory;
mod stick_mouse;
mod system_keys;
pub mod tips;
mod tone_map;
#[cfg(windows)]
mod voice_capture;
pub use rate_change::{own_lowering_at_start, store_keep};
pub mod guests;
pub mod menu_extras;
pub mod mobile_runtime;
pub mod orientation;
pub mod party_audio;
pub mod quick_suspend;
pub mod shortcut_panel;
mod touch;
/// Touchpad passthrough: Raw Input on Windows, evdev on Linux, trackpad touches on macOS.
mod touchpad;
#[cfg(all(target_os = "macos", feature = "demo-library"))]
pub use present::macos_video_check::run as check_metal;

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
mod frame_gen_apple;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    allow(dead_code)
)]
mod frame_gen_metal;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    allow(dead_code)
)]
mod frame_gen_vt;
pub mod lut;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub(crate) mod macos_activity;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos",
    test,
    feature = "test-support"
))]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    allow(dead_code)
)]
pub mod macos_metal_present;
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    allow(dead_code)
)]
pub mod macos_vt;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
mod metalfx;
pub mod session_lock;
mod shader;
// The Mac looks once a second; iOS and tvOS tell of a new route themselves.
#[cfg_attr(target_vendor = "apple", allow(dead_code))]
mod output_watch;
#[cfg(target_os = "linux")]
mod pactl;
pub mod spatial_sound;
pub mod split;
mod upscale;
pub fn metalfx_supported() -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    return metalfx::supported();
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    false
}
static AUDIO_DEVICE_CACHE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Marks the cached SDL playback and recording device lists stale after an audio hotplug event.
pub fn invalidate_audio_device_cache() {
    AUDIO_DEVICE_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

fn cached_device_list(
    cache: &std::sync::Mutex<(u64, Vec<String>)>,
    fetch: fn() -> Vec<String>,
) -> Vec<String> {
    let current_gen = AUDIO_DEVICE_CACHE_GEN.load(std::sync::atomic::Ordering::Acquire);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.0 != current_gen {
        guard.1 = fetch();
        guard.0 = current_gen;
    }
    guard.1.clone()
}

pub use pipeline::sound_period_offered;

pub fn audio_playback_devices() -> Vec<String> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(u64, Vec<String>)>> =
        std::sync::OnceLock::new();
    cached_device_list(
        CACHE.get_or_init(|| std::sync::Mutex::new((0, Vec::new()))),
        pipeline::playback_device_names,
    )
}

pub fn audio_recording_devices() -> Vec<String> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(u64, Vec<String>)>> =
        std::sync::OnceLock::new();
    cached_device_list(
        CACHE.get_or_init(|| std::sync::Mutex::new((0, Vec::new()))),
        microphone::recording_device_names,
    )
}

/// Input channels reported for `device_name` (empty = OS default input) on macOS.
pub fn audio_recording_channels(device_name: &str) -> Vec<mic_channels::InputChannel> {
    microphone::recording_device_channels(device_name)
}
#[cfg(windows)]
mod amf_scaler;
#[cfg(windows)]
pub(crate) mod direct;
pub mod enhance;
pub mod frame_gen;
#[cfg(windows)]
pub mod frame_gen_d3d11;
pub mod frame_warp;
pub mod frame_warp_v2;
#[cfg(any(target_os = "windows", test))]
mod win_modal;
#[cfg(any(target_os = "windows", test))]
mod win_queue;
// The latency benchmark reads the launcher's vblanks with `phase::timing` too.
mod clipboard_sync;
#[cfg(any(target_os = "linux", test))]
pub mod drm_vrr;
#[cfg(any(target_os = "linux", test))]
mod even_refresh;
#[cfg(any(target_os = "linux", test))]
mod glass_turn;
pub mod lfc;
pub mod mic_channels;
pub mod phase;
mod picture_diagnostics;
#[cfg(any(windows, target_os = "linux", test))]
mod pointer_refresh;
pub mod race_probe;
pub mod scan_sync;
pub mod scanline;
mod text_field;
// SteamOS Gamescope VRR overlay warning; its logic is tested on every desktop OS, the live check
// runs on Linux only.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod kms_hdr_calibration;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod kms_overlay;
#[cfg(target_os = "linux")]
pub mod kms_scanout;
pub mod steamos_vrr;
// Goes by Wayland's feedback, or by what Windows tells (`screen_times`); tested everywhere.
#[cfg(any(target_os = "linux", windows, test))]
mod evenness;
#[cfg(any(windows, test))]
mod screen_times;
// The timing CSV names its flags everywhere; the feedback itself is Wayland's.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod wl_presentation;
// Direct scanout on Wayland; its decisions and log text are tested everywhere.
pub(crate) mod pyrowave;
pub mod pyrowave_gpu;
pub mod pyrowave_mode;
pub(crate) mod stage_times;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod wl_scanout;
// amdgpu's sysfs files are Linux's; the parsing is tested everywhere.
#[cfg(target_vendor = "apple")]
mod coreaudio;
#[cfg(windows)]
pub(crate) mod d3d11;
#[cfg(windows)]
pub(crate) mod direct_planes;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) mod gpu_clocks;
/// Whether the settings for AMD graphics, and "AMD stable clocks", can do anything on this computer.
#[cfg(target_os = "linux")]
pub use gpu_clocks::hold::{amd_graphics, offered as amd_stable_clocks_offered};
pub mod gpu_planes;
#[cfg(any(windows, target_vendor = "apple", test))]
mod pull_queue;
pub mod pyrowave_sdk;
#[cfg(windows)]
mod wasapi;
mod wlan;
// Shared SDL_GPU planar presentation used on both Linux (Vulkan) and macOS/iOS (Metal).
#[cfg(unix)]
mod planes_gpu;
// The overlay's meshes on an HDR10 swapchain image; its constants and module are tested everywhere.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod ui_pq;
// Linux-only Vulkan video decode/present tests (`vulkan_video` is stubbed on macOS/iOS).
mod negotiate;
#[cfg(all(test, target_os = "linux"))]
mod vulkan_tests_unix;
pub use negotiate::hlg_requested;
pub(crate) mod connect;
pub mod decoder_cache;
mod ime_guard;
mod input;
pub(crate) use input::{right_alt_to_meta, swap_macos_modifier_key};
mod launch_curtain;
mod microphone_watch;
mod notices;
mod power_watch;
mod remote_keys;
mod remote_pointer;
mod render;
pub use render::LensSupport;
pub use render::display_of_monitor;
mod software_badge;
mod stats;
use microphone_watch::{MICROPHONE_BUSY_EVERY, MicrophoneBusyWatch};

use std::collections::{HashSet, VecDeque};
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use nightjar_core::color;
use nightjar_core::control::{ClientMessage, ControlEvent};
use nightjar_core::http::foundation::AbrRequest;
use nightjar_core::http::{
    App, AppRole, Availability, Error as HttpError, Feature, HardwareMetrics, HostApiError,
    HostClient, LaunchRequest, NativeCapabilities,
};
#[cfg(test)]
use nightjar_core::http::{ClientIdentity, ServerInfo};
use nightjar_core::input::packets::{modifier, mouse_button};
use nightjar_core::sdp::*;
use nightjar_core::session::{
    self, Interrupt, Location, NetworkChange, NetworkHint, RoamingConfig, Session, SessionConfig,
    Stage,
};
use nightjar_policy::health::TrialOffer;
use nightjar_policy::overlay::{HardwareAnswer, HardwarePoll};
use nightjar_policy::stats::{LossWindow, Stats};
use rubylight_protocol::capture_latency::{CaptureClockTracker, CaptureLatencyTracker};
use rubylight_protocol::control::{
    CLOCK_SYNC_MESSAGE_TYPE, HOST_TIMING_MESSAGE_TYPE, HostTimingRequest, LINK_NOTICE_MESSAGE_TYPE,
    LinkNotice, LinkNoticeRequest, LinkState, RECONFIGURE_MESSAGE_TYPE, Reconfigure, SlowerGames,
};
use rubylight_protocol::pipeline_rates::{
    PIPELINE_RATES_MESSAGE_TYPE, PipelineRatesReport, PipelineRatesRequest, UNKNOWN,
};
use rubylight_protocol::present_clock::ClockOffset;
use rubylight_protocol::rate_change::{RateChangeRequest, RateChangeResult};
use sdl3_sys::everything::*;

use crate::config::{
    self, AudioChannels, CodecPreference, HostRecord, MouseMode, OverlayCorner, OverlayMode,
    QualityMode, Settings,
};
use crate::gamepad::{Action, Gamepads};
use crate::hosts_types::Waker;
use crate::keymap;
use crate::media::Hardware;
use crate::strings::{en, tr, trf};
pub use connect::env_flag;
use connect::*;
pub use connect::{
    Attempts, CONNECT_TIMEOUT, ConnectFailed, Connecting, LEAVE_WAIT, connect_timeout_text,
    end_all_before, end_text, idle_auto_rate, jumbo_untested_text, offers_714,
};
pub use frame_warp::frame_warp_notice;
use negotiate::*;
pub use negotiate::{
    base_probe_formats, claimed_color_notice, codec_name, color_probe_formats, hdr_lost_notice,
    plain_formats, probes_color, pyrowave_bitrate_warning, pyrowave_minimum_notice,
    pyrowave_notices_if_stream, stream_mode, yuv444_lost,
};
use pipeline::{Notice, Shared, lock};
use present::{Pacer, PacingMode, VideoTexture, viewport};
use stats::*;
mod adaptation;
mod controls;
mod lifecycle;
mod state;
mod types;

pub use menu_turn::MenuTurn;
pub use state::OverlayCaptureState;
#[cfg(test)]
pub(crate) use state::controller_gate;
use state::*;
#[cfg(feature = "test-support")]
pub use types::joined_toast;
use types::*;
pub use types::{
    AudioOnly, Display, Exit, Facts, HostDiagnostics, LATENCY_CSV, LaunchPlan, MenuSettings,
    Overlay, OverlayChange, Sheet, SheetChord, StartBitrate, Teardown, Wait, host_client_for,
    prune_teardowns, reap_session, sheet_chord, spawn_background, spawn_background_checked,
};

/// A clipboard action, and what ends its transfer once a newer copy comes.
type ClipboardWork = (
    clipboard_sync::AsyncAction,
    std::sync::Arc<nightjar_core::http::TransferCancel>,
);

// Kept in `stream/mod.rs` so `desktop-config`'s `strings::tests` scans every marked stream literal.
const MSG_IMAGE_TOO_LARGE: &str = en("The image is too large for the PC’s clipboard: {}");
const MSG_LOCAL_NOT_PNG: &str = en("The image on this device’s clipboard is no valid PNG: {}");
const MSG_HOST_NOT_PNG: &str = en("The PC sent no valid PNG image: {}");
const MSG_HOST_UNREADABLE_IMAGE: &str = en("The PC could not read this image.");
const MSG_HOST_UNCONVERTIBLE_IMAGE: &str =
    en("The PC could not convert the image on its clipboard.");
const MSG_IMAGE_CLIPBOARD_FORBIDDEN: &str = en(
    "The PC refused its image clipboard to this device. Check the device’s clipboard permissions on the PC; images move only during a stream of this device.",
);
const MSG_IMAGE_CLIPBOARD_NO_ANSWER: &str = en("The PC’s image clipboard did not answer: {}");
const MSG_SHORTCUT_NOT_TAKING_INPUT: &str =
    en("Shortcut was not sent: the stream isn’t taking input right now.");
const MSG_SHORTCUT_NEEDS_SYSTEM_KEYS: &str =
    en("Enable Send system keys to use shortcuts with the Windows key.");
const MSG_MIC_NOT_ACCEPTED: &str = en("{} did not accept the microphone");
const MSG_AUTO_QUALITY_NO_MODE: &str =
    en("Adaptive quality stopped: the stream reported no size or frame rate.");
const MSG_PREVIOUS_STILL_ENDING: &str =
    en("The previous stream is still ending. Please wait a moment and try again.");
const MSG_PREVIOUS_NEVER_ENDS: &str = en(
    "The previous stream does not end: a part of it hangs, often in the graphics driver. Close Nightjar and open it again.",
);
const MSG_CANNOT_USE_MODE: &str = en("This stream cannot use the requested size or frame rate.");
const MSG_COULD_NOT_CHANGE_STREAM: &str = en("Could not change the stream: {}");
const MSG_PC_DECIDES_NEXT_STREAM: &str =
    en("The PC decides from the next stream; this stream keeps its bitrate.");
const MSG_HOST_ABR_START_FAILED: &str = en("The PC did not start its automatic bitrate: {}");
const MSG_REPORT_COPIED: &str = en("Report copied.");
const MSG_REPORT_COPY_FAILED: &str = en("Could not copy the report.");
const MSG_STATS_SAVED: &str = en("Statistics saved to {}");
const MSG_STATS_SAVE_FAILED: &str = en("Could not save statistics: {}");
const MSG_LOCAL_CLIPBOARD_READ_FAILED: &str = en("Could not read the local clipboard.");
const MSG_LOCAL_CLIPBOARD_NO_TEXT: &str = en("The clipboard on this device holds no text.");
const MSG_LOCAL_CLIPBOARD_NO_IMAGE: &str = en("The clipboard on this device holds no image.");
const MSG_LOCAL_CLIPBOARD_IMAGE_READ_FAILED: &str =
    en("Could not read the image on this device’s clipboard: {}");
const MSG_LOCAL_CLIPBOARD_PNG_FAILED: &str =
    en("Could not convert the image on this device’s clipboard to PNG: {}");
const MSG_HOST_IMAGE_READ_FAILED: &str = en("Could not read the PC’s image: {}");
const MSG_HOST_CLIPBOARD_NO_IMAGE: &str = en("The PC’s clipboard holds no image.");
const MSG_STREAM_MENU: &str = en("Control Center");
const MSG_SHORTCUT_NOT_SENT: &str = en("Shortcut was not sent: {}");
const MSG_STREAM_AUDIO_MUTED: &str = en("Stream audio muted");
const MSG_STREAM_AUDIO_UNMUTED: &str = en("Stream audio unmuted");

/// Where automatic bitrate starts after a reconnect and at first claim, shared with Android via
/// `nightjar-policy`.
pub(super) use nightjar_policy::recovery::{automatic_bitrate_start, reconnect_bitrate_start};

pub struct Streaming {
    // Disarm and release before the session closes even when finish() is bypassed.
    remote_pointer: remote_pointer::RemotePointer,
    remote_keys: remote_keys::RemoteKeys,
    /// Owned iOS/tvOS `AVAudioSession` hold moved from `Connecting`, released on finish/background/drop.
    audio_session: Option<crate::ios_bridge::AudioSessionGuard>,
    pub session: Session,
    pub shared: Arc<Shared>,
    pub mobile: mobile_runtime::MobileRuntime,
    /// iPhone and iPad: the connected monitor the picture is on.
    monitor: render::MonitorOutput,
    pub facts: Facts,
    pub pacer: Pacer,
    pub texture: VideoTexture,
    upscaler: Option<upscale::Upscaler>,
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    metalfx: Option<metalfx::Spatial>,
    /// Why MetalFX does not draw the current picture (`metalfx::blocker`), for the overlay.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    metalfx_blocked: Option<&'static str>,
    /// Apple `CADisplayLink` latch reader for phase lock (#116) and `one_waiting`, on macOS 14+ and
    /// iOS 16+.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    macos_display_link: Option<macos_metal_present::native::DisplayLinkLatch>,
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    macos_display_link_probed: bool,
    /// Keeps at most one picture waiting in front of the display (`present_one_waiting`).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    one_waiting: macos_metal_present::OneWaiting,
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    one_waiting_logged_us: u64,
    /// Whether these presents work on this display, and what the log said about them.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    one_waiting_said: macos_metal_present::Said,
    /// Whether a Mac's display follows a Real VRR stream (`present_to_follow`).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    follows: macos_metal_present::Follows,
    /// Keeps a core from dozing between the pictures of a Real VRR stream.
    #[cfg(target_os = "macos")]
    awake: macos_metal_present::Awake,
    /// `NSProcessInfo` latency-critical activity token inhibiting App Nap and timer coalescing
    /// while streaming (nightjar#274).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    _macos_activity: Option<macos_activity::LatencyActivity>,
    /// AI enhancement (`config::Upscaling::Ai`) for the current picture shape and output size.
    #[cfg(windows)]
    enhancer: Option<enhance::Enhancer>,
    /// Reversible per-frame reason why AI enhancement bypassed a hardware-decoded picture
    /// (e.g. full-range PQ HDR), shown in `upscaling_line()`.
    #[cfg(windows)]
    ai_enhance_reason: Option<&'static str>,
    upscale_failed: bool,
    /// The swapchain as of the last pictures, logged once on a change.
    #[cfg(target_os = "linux")]
    kms_last_flip_us: Option<u64>,
    #[cfg(target_os = "linux")]
    phase_source_logged: Option<(&'static str, u64)>,
    #[cfg(target_os = "linux")]
    phase_missing_logged: bool,
    #[cfg(target_os = "linux")]
    phase_first_miss_us: Option<u64>,
    phase: phase::Phase,
    /// True once at least one phase-lock report was sent in the current fixed-refresh stretch,
    /// so switching back to active VRR or turning V-Sync off sends [`Report::RELEASE`] once.
    phase_reported: bool,
    /// What the PC was told this display needs of a game slower than the stream.
    slower_games: SlowerGames,
    /// Whether racing the display's beam can work here, once the beam race is on and a picture is
    /// shown; on a VRR stream that tears, whether the display refreshes on present (`sync_vrr`).
    race_probe: Option<race_probe::RaceProbe>,
    /// The display check for VRR: the stream presents with tearing, and a display found to scan
    /// at its own rate gets the pacing it would have without VRR (off under `NIGHTJAR_VRR_CHECK=0`,
    /// for measurement runs); and `NIGHTJAR_VRR_SYNC` on a VRR stream.
    vrr: present::VrrPacing,
    /// False under `NIGHTJAR_PRESENT_SKIP=0`: every present waits behind the last, the A side of an
    /// A/B run (`present::skips_instead_of_waiting`).
    skip_over_waiting: bool,
    /// `NIGHTJAR_PRESENT_DEADLINE_US` for measurement runs, in place of the path's own
    /// (`Streaming::deadline_us`).
    present_deadline_us: Option<i64>,
    /// `NIGHTJAR_HELD_MARGIN_US` for measurement runs: the desktop's deadline a held picture's turn
    /// must make, which says which turn a late picture takes (`Streaming::held_margin_us`); the phase
    /// report aims the host's frames at the present lead instead (`phase::held_present_lead_us`).
    held_margin_us: Option<u64>,
    /// `NIGHTJAR_HELD_GUARD_US` for measurement runs: how long after the refresh that opens a held
    /// picture's turn its present goes out, and so how much of the refresh the swap chain has to
    /// latch it. Read once when the stream starts (`phase::held_guard_from_env`), 0.4 ms unless set,
    /// and clamped to half a refresh at use; the phase report aims the host's frames at that lead
    /// (`phase::held_present_lead_us`).
    held_guard_us: u64,
    /// `NIGHTJAR_HELD_REPORT=0` for measurement runs: a held stream's phase reports count to
    /// each refresh instead of each turn (60 fps on 120 Hz then missed 6.7% of turns, against 0.2%).
    held_report_refresh: bool,
    /// The refresh a held stream's last picture was shown at (`phase::HeldAnchor`).
    held_anchor: phase::HeldAnchor,
    /// How long the last picture fractional V-Sync held waited for its turn, for the timing CSV.
    held_wait_us: Option<u64>,
    /// How long the draws after a hold took, with Frame Warp (`present::DrawTime`).
    held_draw: present::DrawTime,
    /// The turns of a held stream on a display that tells the time it showed a picture, not its
    /// refresh (`phase::HeldClock`: Wayland's presentation feedback, a KMS commit).
    held_clock: phase::HeldClock,
    /// Fractional V-Sync was asked for where pictures can't be held, and the log said so.
    held_untimed_logged: bool,
    /// The hold the log last named.
    held_logged: u32,
    /// Whether the swap chain's statistics, which Windows' held turns count from, can be read.
    held_stats: phase::StatsWatch,
    /// Whether the last present that tried it could go without waiting: not on a renderer without a
    /// DXGI swap chain, a Linux display without sync control, or macOS 13, without a display link.
    no_wait_present: bool,
    /// Presents that wait here, reading this thread's input (`present::ReadingWait`).
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    reading_wait: present::ReadingWait,
    /// The picture skipped last, drawn after all if no newer one comes, and how long a refused
    /// present tries again (from `NIGHTJAR_PRESENT_HOLD_US` for measurement runs).
    skipped: present::SkippedPicture,
    #[cfg(target_os = "windows")]
    queued_flip: win_queue::QueuedFlip,
    /// That picture, counted as shown if it is drawn after all and as replaced if a newer one comes.
    skipped_picture: Option<present::Pending>,
    /// `VideoTexture::destroy_epoch` when `skipped_picture` was uploaded (or drawn into it).
    uploaded_epoch: u64,
    /// Finds pictures that missed their refresh, for `skipped`.
    miss_watch: present::MissWatch,
    /// When the pictures came on the screen, for the `evenness:` line.
    #[cfg(windows)]
    screen_times: screen_times::ScreenTimes,
    /// Finds gamescope's FIFO queue holding a V-Sync stream's pictures back (Nightjar #181).
    #[cfg(target_os = "linux")]
    gamescope_fifo: present::FifoWatch,
    /// Whether the renderer has the sync interval of Balanced's grid or of frame generation
    /// (`linux_interval`).
    #[cfg(target_os = "linux")]
    newest_presents: bool,
    /// How long a stream that skips keeps a new place from the host (`phase::SteadyReports`), from
    /// `NIGHTJAR_PHASE_STEADY_WINDOWS` for measurement runs, 0 to send every report as it is.
    phase_steady_windows: u32,
    /// Presents `VrrSync::Scan` held for a scan under way, and how long in all (ns).
    scan_waits: (u32, u64),
    /// What those presents met besides the beam (`scan_sync`): how long the drawing and the flip
    /// took, and the presents that found the one before still on its way.
    scan_tally: scan_sync::Tally,
    /// Cached D3D11 event query for `scan_sync::finish_drawing`, dropped when the stream ends.
    scan_query: scan_sync::DrawQuery,
    /// Last render output size seen on Windows and Linux: on Windows a change drops cached
    /// back-buffer RTVs and runs one `SDL_RenderClear` so SDL flushes `D3D11_UpdateForWindowSizeChange`;
    /// on Linux OpenGL it keeps a resize frame from skipping the clear.
    #[cfg(any(windows, target_os = "linux"))]
    last_output_size: (i32, i32),
    /// A `VrrSync::Scan` present has its drawing finished first and waits for the present before
    /// it to start its scan. `NIGHTJAR_VRR_SETTLE=0` leaves it to the beam's reading alone, as
    /// Nightjar 5.3.0 had it, and only counts (a measurement switch).
    scan_settles: bool,
    /// Repeats the held picture before a VRR panel refreshes by itself (`lfc`), while the display
    /// check has the display's scan and found it refreshing on present.
    keeper: Option<lfc::Keeper>,
    /// The keeper repeats now: the stream tears whole pictures onto a display the check found
    /// refreshing on present.
    keeper_on: bool,
    /// Whether the keeper repeats pictures, only counts the ones that met a scan, or stays off.
    repeats: lfc::Repeats,
    /// The flip history of `VrrSync::Blank`: its last present and how each present was latched.
    flip_guard: present::FlipGuard,
    pub overlay_visible: bool,
    /// Whether the built-in PC virtual keyboard overlay is currently visible.
    virtual_keyboard_visible: bool,
    /// Whether the Hold-Start radial quick wheel or disconnect countdown overlay is currently visible.
    radial_wheel_visible: bool,
    /// Whether the MCP AI agent safety/approval/killed banner is currently visible.
    agent_banner_visible: bool,
    /// True while an MCP agent approval banner (`AwaitingApproval`) mandates local cursor release
    /// so focus-gain, click-to-capture, and `direct_motion` cannot recapture the cursor.
    agent_approval_holds_cursor: bool,
    /// True while a mouse/touch/pen sequence initiated on `agent_banner_rect` is active so
    /// `direct_motion` never steals clicks or relative motion mid-interaction.
    agent_banner_pointer_active: bool,
    /// Unified capture restoration state across nested overlays (Control Center, PC virtual
    /// keyboard, and MCP agent banner cursor release).
    overlay_capture: OverlayCaptureState,
    /// A menu has the mouse and the PC was not told that the stream gave it up: it leaves its
    /// cursor out of the video until the menu closes ([`mouse_mode::keeps_cursor_out`]).
    cursor_kept_out: bool,
    /// The pictures on a display plane when Nightjar draws straight to the display.
    #[cfg(target_os = "linux")]
    pub kms: Option<kms_scanout::Scanout>,
    pub overlay_mode: OverlayMode,
    pub overlay_corner: OverlayCorner,
    /// The overlay's opacity in percent; the Control Center's slider changes it and keeps it.
    pub overlay_opacity: u32,
    /// The opacity as last kept in the settings; see `take_overlay_opacity_change`.
    overlay_opacity_kept: u32,
    /// The overlay's size in percent, 0 for Automatic; the Control Center's list changes it.
    pub overlay_size: u32,
    /// The size as last kept in the settings; see `take_overlay_size_change`.
    overlay_size_kept: u32,
    /// The values Compact shows; the Control Center's list changes them.
    pub compact_metrics: u32,
    /// Those as last kept in the settings; see `take_compact_metrics_change`.
    compact_metrics_kept: u32,
    /// The overlay as last kept in the settings; see `take_overlay_change`.
    overlay_kept: (bool, OverlayMode, OverlayCorner),
    /// The stream menu's other settings as last kept; see `keep_menu_changes`.
    menu_kept: MenuSettings,
    pub overlay: Overlay,
    /// Structured measurements from the most recent overlay window.
    pub last_measures: overlay::Measures,
    /// That decoding fell back to software, and the badge that says so for a while.
    software_decoding: software_badge::SoftwareDecoding,
    /// When to ask the host for its hardware readings, and the last sample while it may show.
    hardware_poll: HardwarePoll,
    hardware: Option<HardwareMetrics>,
    /// This device's battery and heat, and the notice about heat.
    power_watch: power_watch::PowerWatch,
    power: nightjar_policy::power::Meter,
    heat_watch: nightjar_policy::power::HeatWatch,
    /// What the host last said about holding the bitrate down for the network; `None` while it has not.
    link_notice: Option<LinkNotice>,
    /// The stream said once that the PC lowered the bitrate (`notices::link_lowered_toast`).
    link_lowered_told: bool,
    /// Client set a bitrate on this RTSP session (`set_bitrate` or `0x553C`), making host `0x5538` stand back.
    client_took_bitrate: bool,
    /// What the PC said about how this stream started (`Notice::LaunchWarning`), kept for the
    /// Control Center once its toast is gone.
    launch_notice: Option<String>,
    /// Keep my bitrate as the stream menu last turned it, for the main settings to keep; see
    /// `take_keep_change`.
    keep_change: Option<bool>,
    /// The bitrate the player keeps for the next streams; see `take_start_bitrate`.
    start_bitrate_change: Option<u32>,
    /// The host's latest pipeline frame rates; `None` until it sends them.
    pipeline_rates: Option<PipelineRatesReport>,
    pub exit: Option<Exit>,
    /// Latched true whenever render-device loss is observed on this stream (SDL event, native
    /// Vulkan `VK_ERROR_DEVICE_LOST`, or D3D11 removal), even if another exit reason already
    /// populated `self.exit` so renderer recovery is never masked.
    render_device_lost: bool,
    /// The Settings section to open once the stream has ended, as the Control Center's Controller settings asks.
    pub settings_after: Option<&'static str>,
    /// The player hid the floating button where its setting shows it, or the other way around, until
    /// the Control Center opens or the stream ends.
    pub floating_button_turned: bool,
    /// The Control Center's Controller settings was chosen once: the second choice leaves the stream.
    pub settings_asked: bool,
    /// Nightjar closes once this stream ends (a command-line start that quits on exit, an autostream
    /// run), so the Control Center offers no way to Settings.
    pub closes_app: bool,
    /// What the sound settled on is in the PC's record, but not on disk yet.
    pub sound_unsaved: bool,
    pub toast: Option<(String, Instant)>,
    pub toast_is_drop: bool,
    /// The route toward the PC is gone: the lost-network notice stays until one returns.
    pub network_lost: bool,
    /// The network moved under this stream (a roam, or a route its connection cannot follow): a
    /// reconnect no longer takes the path the jumbo packets were tested on.
    network_moved: bool,
    /// The next automatic reconnect starts without its delay (a network came back).
    retry_now: bool,
    pub host_id: u64,
    pub settings: Settings,
    pub plan: LaunchPlan,
    /// The notice that Controllers is Off while a controller is connected, said once a stream.
    controllers_off: crate::app_types::ControllersOffNotice,
    /// A key already said that this stream takes only controllers.
    controllers_only_told: bool,
    microphone: Option<microphone::Microphone>,
    /// USB forwarding, while the setting is on and the PC forwards this device's.
    pub usb: Option<crate::usb::Panel>,
    /// Why the setting is on but the stream controls offer no USB devices.
    pub usb_refused: Option<&'static str>,
    cursor: cursor::Cursor,
    cursor_warning: bool,
    text_field: text_field::TextField,
    /// RAII guard suspending Windows IME while keyboard input is captured into the stream.
    ime_guard: ime_guard::StreamImeGuard,
    /// The keyboard layout last reported to the host and single-flight probe state.
    keyboard_layout: text_field::KeyboardLayoutState,
    clipboard_busy: bool,
    /// Clipboard sync, while the PC offered it.
    clipboard_sync: Option<clipboard_sync::Sync<clipboard_sync::Sdl>>,
    /// Serialized background worker channel for clipboard HTTPS/file-staging actions.
    clipboard_async_tx: Option<std::sync::mpsc::Sender<ClipboardWork>>,
    command: CommandGate,
    audio_status: ([u8; 16], Instant),
    controller_mouse_active: bool,
    /// When the next 250 Hz controller-mouse tick is due, so `wait()` wakes right on cadence.
    controller_mouse_next_tick: Option<Instant>,
    /// True while the host OS session is locked: silences playback regardless of focus or settings.
    session_locked: bool,
    /// Whether the microphone was muted already as the computer was locked, until it is unlocked.
    muted_before_lock: Option<bool>,
    /// A Guide held for the setting's time asks for the stream menu; main opens it with the window.
    guide_menu: bool,
    /// A Guide press waits on the loop's tick, so the loop wakes often.
    guide_waiting: bool,
    /// Tells input that waited from a clock that drifts, for the log.
    lateness: late_input::Lateness,
    /// The PC's night mode and headphone surround switches in the stream controls.
    pub host_audio: menu_extras::HostAudio,
    /// The output this device plays on now, for Spatial sound.
    spatial_sound: spatial_sound::Live,
    /// The launcher shows the final notice once the stream window goes away.
    pub access_ended: bool,
    /// Join requests and guests of this device's game, on a PC that offers them.
    pub guests: guests::Guests,
    /// Steam store ID from the launch until the PC reports a game or explicitly clears it.
    running_game: Option<Option<u32>>,
    /// Suspend game and Resume game, on a PC that announced Quick Suspend (0x554B).
    pub quick_suspend: quick_suspend::QuickSuspend,
    /// The launch curtain over the picture while the game starts; None without one.
    curtain: Option<launch_curtain::StreamCurtain>,
    pub pending_command: Option<usize>,
    pub bitrate_busy: bool,
    /// The bitrate set while the PC still answered another request: it goes out after the answer.
    /// Kept apart from the slider's, which the stream doctor's trial moves to its own.
    bitrate_again: Option<u32>,
    /// The toast that packed full chroma's copies leave the decoder behind was shown (`doctor::packed_hint`).
    packed_hint_shown: bool,
    pub bitrate_kbps: u32,
    pub adaptive_bitrate: bool,
    bitrate_policy: Option<bitrate::Bitrate>,
    /// A Foundation PC's own bitrate controller, on in place of `bitrate_policy`.
    host_abr: Option<host_abr::HostAbr>,
    /// The request that turns it on, while the stream may end before the PC answers.
    host_abr_start: Option<host_abr::AbrStart>,
    /// The request that turns it off, while it may still be in flight.
    host_abr_stop: Option<host_abr::AbrStop>,
    /// The stream doctor: its report in the stream menu and after the stream, and the bitrate trial.
    doctor: doctor::Doctor,
    doctor_v2: doctor_v2::DoctorV2,
    /// What this stream leaves for the stream tips.
    tips: tips::Tips,
    /// Rate changes over 0x553C, on a stream that takes them.
    pub rate_change: Option<rate_change::RateChange>,
    /// Instant replay over 0x554A, on a stream that offers it.
    dvr: Option<dvr::Dvr>,
    /// Couch Party Audio routing & spatial mix (`0x554C` + Native API `/audio/party`).
    party_audio: party_audio::PartyAudio,
    quality_policy: Option<quality::Quality>,
    quality_ceiling: Reconfigure,
    /// The decoder sampling window: its start on the session clock and the requested mode it counts.
    decode_window_us: u64,
    decode_generation: i64,
    pub requested_mode: Reconfigure,
    pending_mode: Option<(Reconfigure, Instant)>,
    /// The request a timeout cleared, kept until a picture of its size arrives late: the PC
    /// applied it after all, and the rate and settings it asked for are applied with the picture.
    late_mode: Option<Reconfigure>,
    /// Pictures whose RTP timestamps show the rate a reconfigure asked for (`shows_rate`), and
    /// the mode before it was asked, restored whole when the host does not apply it.
    fps_evidence: u32,
    mode_before: Option<ModeBefore>,
    /// The sizes decoded pictures are cropped to past an encoder's alignment padding.
    stream_sizes: render::StreamSizes,
    /// When to ask for the size of a changed display ([`Self::follow_display`]).
    display_change: Option<Instant>,
    controls_room: adaptation::ControlsRoom,
    /// The window's pixel size on the screen it last stood on: a fold or unfold of a phone that
    /// folds (iPhone Duo) moves it to the other screen ([`Self::panel_resized`]).
    panel_size: (u32, u32),
    last_arrival: Option<(u32, u64)>,
    /// Emptied buffer `pump` swaps with the decoder's queue, so taking a frame allocates nothing
    /// and holds the decoder's lock only for the swap.
    taken_frames: VecDeque<pipeline::Decoded>,
    jitter_ms: f64,
    focused: bool,
    pub microphone_muted: bool,
    /// Microphone only: the microphone could not be opened or stopped working, so nothing goes.
    pub microphone_unavailable: bool,
    /// Microphone only: asks the PC whether another device's microphone plays instead.
    microphone_busy: Option<MicrophoneBusyWatch>,
    pub export_statistics: bool,
    pub export_problem_report: bool,
    statistics: VecDeque<String>,
    pub menu_visible: bool,
    /// When it opened and closed: a closed one may fade out over the game.
    pub menu_turn: MenuTurn,
    /// Whether the UI's Session page is open (synced by the UI shell each frame).
    pub session_page_open: bool,
    /// Whether the UI's Session page has an active request in flight (keeps the page/menu open).
    pub session_page_busy: bool,
    /// Set by Ctrl+Alt+Shift+H when the Session page is open so the UI shell closes it first.
    pub close_session_page_requested: bool,
    /// Quit game was confirmed on a PC without the native API: leaving quits the game too.
    pub quit_on_leave: bool,
    /// Leaving from outside the app (such as the iOS Live Activity) cannot ask before quitting
    /// the game, so it leaves the stream and keeps the game running even if quit-on-leave is on.
    pub keep_game_on_leave: bool,
    /// The shortcut sheet over the stream controls, and how it was opened.
    pub shortcut_sheet: Option<Sheet>,
    keys_down: HashSet<u16>,
    /// A keyboard trigger waiting for the physical modifiers to be released.
    pending_macro: crate::shortcuts_runtime::MacroHotkey,
    /// Allocated only for the lifetime of a chord or timed sequence.
    shortcut_held: Option<Box<crate::shortcuts_runtime::Playback>>,
    mouse_down: HashSet<u8>,
    physical_left_in_mouse_down: bool,
    touch: touch::Touch,
    /// The system keeps three- and four-finger touches for itself (`finger_taps`), as last looked.
    taps_kept: bool,
    touchpad: touchpad::Touchpad,
    captured: bool,
    /// As `captured`, but also where the PC takes only controllers ([`controls::in_game`]).
    in_game: bool,
    /// Whether the window was full screen at the last pass (`follow_fullscreen`).
    fullscreen: bool,
    #[cfg(target_os = "macos")]
    mac_window: mac_window::Watch,
    /// Where the system keys go since the hotkey or Control Center row was used; None follows
    /// "Send system keys".
    system_keys_toggled: Option<bool>,
    /// An Alt or Win that was the last key sent down, and when (`system_keys::lone_after_press`).
    lone_modifier: Option<(u16, u64)>,
    /// When the window last got the keyboard, in SDL's nanoseconds.
    focus_gained_at: u64,
    /// Absolute input (Desktop pointer); in automatic mouse mode, its decision as applied.
    absolute: bool,
    /// Automatic mouse mode, with its setting on and a PC that reports its cursor's state
    /// (`automatic_mouse.rs`); None keeps Captured, or Desktop pointer, as before.
    mouse_auto: Option<mouse_mode::AutoMouse>,
    /// The active window mouse confinement rectangle `(x, y, w, h)` in window units, shared by
    /// automatic mouse mode host clips and explicit pointer region lock (`pointer_region_lock`).
    confined_rect: Option<(i32, i32, i32, i32)>,
    /// Captured motion sent from the thread that reads the mouse.
    pub direct_motion: direct_motion::DirectMotion,
    /// Wi-Fi in media streaming mode for the stream, re-armed on WLAN roam/reconnect events.
    #[cfg(windows)]
    wlan: Option<wlan::StreamingMode>,
    offset: ClockOffset,
    /// Conservative clock-sync tracker unified over both Rubylight 0x5537 and Vibepollo 0x5510/0x5511.
    capture_clock: CaptureClockTracker,
    /// Rolling 5-second capture-to-display (or capture-to-submit) latency tracker for the HUD.
    capture_latency: CaptureLatencyTracker,
    /// The client timing CSV (`NIGHTJAR_TIMING_CSV`), off by default.
    timing_csv: Option<crate::timing_csv::TimingCsv>,
    /// What reached the glass: wp_presentation feedback of each picture (Wayland).
    #[cfg(target_os = "linux")]
    glass: wl_presentation::Glass,
    /// The window stays without tearing while a stream that lives in it found that it must
    /// (`sdl::leave_tearing`).
    #[cfg(target_os = "linux")]
    _in_window: crate::sdl::InWindow,
    /// The stream's presents, and how many the GPU renderer drew straight into the swapchain.
    #[cfg(target_os = "linux")]
    window_target: WindowTargetCount,
    /// The HDR mastering metadata last handed to the HDR10 swapchain (`sdl::set_swapchain_hdr_metadata`):
    /// None before any, `Some(None)` for unknown.
    #[cfg(target_os = "linux")]
    swapchain_hdr_metadata: Option<Option<crate::sdl::SwapchainHdrMetadata>>,
    rtp_clock: RtpClock,
    last_probe: Instant,
    window: Window,
    last_counters: (u64, u64, u64, u64, u64, u64, u64),
    last_decode_samples: u64,
    last_video_bytes: u64,
    last_wire_bytes: u64,
    last_audio_bytes: u64,
    host_average: HostAverage,
    /// Early frames and fallbacks at the last overlay update.
    last_early: (u64, u64),
    last_video: (u64, u64, u64),
    /// What may be judged of the frames lost, and of PyroWave's with the records lost within them.
    loss_window: LossWindow,
    pyrowave_loss_window: LossWindow,
    /// Frames PyroWave's decoder passed over at the last overlay update, the seconds in a row it
    /// has been behind, and whether the stream has said so (`stats::fell_behind`).
    last_skipped: u64,
    behind: stats::Behind,
    started: Instant,
    first_frame: bool,
    /// When the first whole picture of the PC's was seen to be here, shown or not.
    picture_came: Option<Instant>,
    /// Pictures in a row the presenter could not show.
    unshown: render::Unshown,
    /// Nobody sees the window: nothing is drawn.
    unseen: render::Unseen,
    /// The log's line about the surface's size.
    surface_line: render::SurfaceLine,
    /// This pass's picture is read back (a screenshot, the MCP agent): it is drawn in any case.
    pub capture_wanted: bool,
    /// Pictures shown at least once since the last overlay redraw.
    pub needs_redraw: bool,
    /// The held picture again while the desktop's pointer moves over it.
    #[cfg(any(windows, target_os = "linux"))]
    pointer_refresh: pointer_refresh::PointerRefresh,
    /// The held picture again before a VRR screen would refresh by itself.
    #[cfg(target_os = "linux")]
    even_refresh: even_refresh::EvenRefresh,
    /// The window is on a Wayland desktop other than gamescope.
    #[cfg(target_os = "linux")]
    on_wayland: bool,
    /// Each present waits until the screen took the one before (`glass_turn`).
    #[cfg(target_os = "linux")]
    turns: bool,
    #[cfg(target_os = "linux")]
    turns_said: bool,
    /// Fallback deadline for a once-a-second overlay update when no video frame arrives first.
    overlay_redraw_at: Option<Instant>,
    /// Whether an HDR stream is shown on HDR output, as it settles (`present` follows it); None
    /// for a stream without HDR.
    hdr_output: Option<HdrOutput>,
    /// The last display report (`send_display_caps`) counted on video planes for HDR.
    reported_on_planes: bool,
    timings: VecDeque<(u32, u64)>,
    /// Frame Warp's shift for each present, while the stream runs it (`Facts::frame_warp`).
    frame_warp: Option<frame_warp::Presenter>,
    /// Frame generation, with the setting on.
    frame_gen: Option<frame_gen::presenting::Presenting<frame_gen::platform::Generator>>,
    /// Client-side 3D LUT color calibration state, GPU texture, and session A/B toggle.
    lut: lut::StreamLut,
    /// This stream's half of a split screen, while it shares the window (`split`).
    split: Option<split::SplitState>,
    /// The magnifier's lens over the picture, while the player has it open.
    lens: render::Lens,
}

impl Streaming {
    /// Compact's line with the player's own choice of values; None while that is a new install's
    /// ([`Overlay::compact`]). Made when the overlay is drawn, once per window.
    pub fn compact_choice(&self) -> Option<overlay::Compact> {
        (self.compact_metrics != nightjar_policy::overlay::COMPACT_METRICS).then(|| {
            overlay::chosen(
                &self.last_measures,
                self.compact_metrics,
                self.hardware.as_ref(),
            )
        })
    }

    /// When the PC took the readings the overlay has now.
    pub fn hardware_sampled_at(&self) -> Option<i64> {
        self.hardware.as_ref().map(|pc| pc.sampled_at_unix_ms)
    }

    /// Whether the overlay in view shows the host's readings, which are only asked for then.
    fn shows_hardware(&self) -> bool {
        self.overlay_visible
            && (!self.overlay_mode.one_line()
                || self.overlay_mode == OverlayMode::Compact
                    && self.compact_metrics & nightjar_policy::overlay::METRIC_HOST_HW != 0)
    }

    /// Whether the compact overlay appends device battery percentage and local clock time.
    pub fn compact_overlay_device_info(&self) -> bool {
        // An Apple TV has no battery and shows the time itself: the row is hidden there too.
        !cfg!(target_os = "tvos") && self.settings.compact_overlay_device_info
    }

    /// This device's battery charge for the compact overlay; `None` without a battery.
    pub fn battery_percent(&self) -> Option<u8> {
        self.power.latest().percent
    }

    /// Returns `Some((lut_label, enabled))` when a LUT-capable presenter has an eligible 3D LUT
    /// loaded for the active display, driving the Control Center Picture tab A/B toggle.
    pub fn color_lut_toggle_available(&self) -> Option<(&str, bool)> {
        self.lut.toggle_available()
    }

    /// Toggles the session-only 3D LUT A/B bypass without unloading the GPU 3D texture.
    pub fn set_color_lut_session_enabled(&mut self, enabled: bool) {
        if self.lut.set_session_enabled(enabled) {
            self.needs_redraw = true;
        }
    }

    /// Resolves effective `(output_is_hdr, transfer)` and prepares the active 3D LUT pass BEFORE
    /// KMS scanout, `video_only`/`pq_target`, and `draw_direct` run.
    ///
    /// `allow_packed_mode_change` must be `true` ONLY immediately before a fresh decoded picture
    /// upload so redraw-only paths and A/B toggles never destroy an already-uploaded packed picture.
    pub(super) fn prepare_color_lut(
        &mut self,
        renderer: *mut SDL_Renderer,
        incoming: Option<&pipeline::Decoded>,
        enhancer_sdr_to_hdr: bool,
        allow_packed_mode_change: bool,
    ) {
        if !self.lut.has_any_enabled_for_display() {
            if self.lut.is_active() {
                // Ensure any stale GPU pass from a prior display is cleared.
                // SAFETY: `renderer` is the live SDL renderer of the presenting thread.
                let _ = unsafe {
                    self.lut.prepare(
                        renderer,
                        false,
                        nightjar_policy::color_lut::StreamTransfer::Sdr,
                    )
                };
            }
            if allow_packed_mode_change {
                self.texture.set_direct_packed(
                    self.settings.upscaling == config::Upscaling::Bilinear
                        && !self.lens_reads_texture(),
                );
            }
            return;
        }
        let renderer_hdr = crate::sdl::hdr_available(renderer);
        let debounced_hdr = self.hdr_output.map(|o| o.shown);
        let (tex_hdr, tex_transfer) = if let Some(decoded) = incoming {
            self.texture.incoming_hdr_and_transfer(decoded)
        } else {
            (self.texture.is_hdr(), self.texture.stream_transfer())
        };
        let (effective_hdr, effective_transfer) = lut::effective_lut_domain(
            debounced_hdr,
            tex_hdr,
            tex_transfer,
            enhancer_sdr_to_hdr,
            renderer_hdr,
        );
        // SAFETY: `renderer` is the live SDL renderer of the presenting thread.
        let outcome = unsafe {
            self.lut
                .prepare(renderer, effective_hdr, effective_transfer)
        };
        if let Some(toast) = outcome.toast {
            self.add_toast(toast);
        }
        if allow_packed_mode_change {
            self.texture.set_direct_packed(
                self.settings.upscaling == config::Upscaling::Bilinear
                    && !lut::gates_direct_paths(outcome.active)
                    && !self.lens_reads_texture(),
            );
        }
    }

    /// Whether the pictures are on a display plane now, so the overlay draws into its own plane.
    pub fn kms_engaged(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.kms.as_ref().is_some_and(kms_scanout::Scanout::engaged);
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Sends the keyboard layout to a host that takes it, at the start and when it changed.
    /// On Linux, probing reads files and runs `gsettings`, so it runs off the SDL main thread.
    fn report_keyboard_layout(&mut self) {
        if !self.facts.keyboard_layout {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if !self.keyboard_layout.begin_probe() {
                return;
            }
            let shared = self.shared.clone();
            if std::thread::Builder::new()
                .name("keyboard-layout".into())
                .spawn(move || {
                    shared.notify(Notice::KeyboardLayout(text_field::current_layout()));
                })
                .is_err()
            {
                let (_, reprobe) = self.keyboard_layout.finish_probe(None);
                if self.keyboard_layout.note_unknown_once() {
                    eprintln!("nightjar: keyboard layout probe failed to spawn");
                }
                if reprobe {
                    self.report_keyboard_layout();
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.apply_keyboard_layout(text_field::current_layout());
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn on_keyboard_layout_probe(
        &mut self,
        layout: Option<rubylight_protocol::keyboard_layout::KeyboardLayout>,
    ) {
        let (candidate, reprobe) = self.keyboard_layout.finish_probe(layout);
        self.send_keyboard_layout(candidate);
        if reprobe {
            self.report_keyboard_layout();
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn apply_keyboard_layout(
        &mut self,
        layout: Option<rubylight_protocol::keyboard_layout::KeyboardLayout>,
    ) {
        let candidate = self.keyboard_layout.candidate(layout);
        self.send_keyboard_layout(candidate);
    }

    fn send_keyboard_layout(
        &mut self,
        candidate: Option<rubylight_protocol::keyboard_layout::KeyboardLayout>,
    ) {
        if !self.facts.keyboard_layout {
            return;
        }
        let Some(layout) = candidate else {
            if self.keyboard_layout.note_unknown_once() {
                eprintln!("nightjar: keyboard layout unknown, not reported");
            }
            return;
        };
        match self
            .session
            .send(ClientMessage::KeyboardLayout(layout.clone()))
        {
            Ok(()) => {
                eprintln!(
                    "nightjar: keyboard layout {:?} {}",
                    layout.source, layout.tag
                );
                self.keyboard_layout.mark_sent(layout);
            }
            Err(error) => {
                eprintln!(
                    "nightjar: could not report the keyboard layout {}: {error}",
                    layout.tag
                );
            }
        }
    }

    /// Starts clipboard sync with a PC that offered it, and says so when a Rubylight PC did not.
    fn start_clipboard_sync(&mut self) {
        if !self.settings.clipboard_sync || self.facts.role == AppRole::RemoteMonitor {
            return;
        }
        if !self.facts.clipboard_sync {
            eprintln!("nightjar: clipboard sync: the PC did not offer it");
            if self.plan.info.capabilities.supports_clipboard_sync_query() {
                self.show_toast(tr("Clipboard sync is off: the PC did not offer it. It must allow this device to read and write its clipboard."));
            }
            return;
        }
        let images = self.facts.image_clipboard;
        let files_upload = self
            .plan
            .info
            .capabilities
            .has(nightjar_core::http::Feature::FileUpload);
        let files_download = self
            .plan
            .info
            .capabilities
            .has(nightjar_core::http::Feature::FileDownload);
        let (sync, hello, startup_actions) = clipboard_sync::Sync::start_with_caps(
            clipboard_sync::Sdl,
            images,
            files_upload,
            files_download,
        );
        match self.session.send(hello) {
            Ok(()) => {
                eprintln!(
                    "nightjar: clipboard sync on (images={images}, files_up={files_upload}, files_down={files_download})"
                );
                self.clipboard_sync = Some(sync);
                for action in startup_actions {
                    self.enqueue_clipboard_sync_action(action);
                }
            }
            Err(error) => {
                eprintln!("nightjar: clipboard sync: could not start: {error}");
                self.show_toast(trf("Clipboard sync could not start: {}", &[&error]));
            }
        }
    }

    fn clipboard_sync_step(&mut self, mut step: clipboard_sync::Step) {
        let mut all_ok = true;
        for message in step.sends.clone() {
            if let Err(error) = self.session.send(message) {
                eprintln!("nightjar: clipboard sync: could not send a copy: {error}");
                all_ok = false;
                break;
            }
        }
        if all_ok
            && !step.sends.is_empty()
            && let Some(sync) = self.clipboard_sync.as_mut()
        {
            sync.confirm_sent(&mut step);
        }
        for action in step.actions {
            self.enqueue_clipboard_sync_action(action);
        }
        if let Some(toast) = step.toast {
            self.show_toast(toast);
        }
    }

    fn enqueue_clipboard_sync_action(&mut self, action: clipboard_sync::AsyncAction) {
        let Some(stop) = self.clipboard_sync.as_ref().map(|sync| sync.transfers()) else {
            return;
        };
        if self.clipboard_async_tx.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<ClipboardWork>();
            let shared = self.shared.clone();
            if std::thread::Builder::new()
                .name("clipboard sync io".into())
                .spawn(move || {
                    for (action, stop) in rx {
                        let client = lock(&shared.host_client).clone();
                        let done =
                            clipboard_sync::run_async_action(client.as_deref(), action, &stop);
                        shared.notify(Notice::ClipboardSyncAsync(done));
                    }
                })
                .is_ok()
            {
                self.clipboard_async_tx = Some(tx);
            } else {
                return;
            }
        }
        if let Some(tx) = &self.clipboard_async_tx
            && tx.send((action, stop)).is_err()
        {
            self.clipboard_async_tx = None;
        }
    }

    /// Follows the host's focused text field with SDL text input, once per frame.
    pub fn follow_text_field(&mut self, window: *mut SDL_Window) {
        #[cfg(target_os = "tvos")]
        if self.text_field.active() {
            let editing =
                crate::ios_bridge::text_field_editing(crate::ios_bridge::uikit_window(window));
            self.text_field.left(editing);
        }
        self.clear_password_on();
        self.text_field.apply(window, self.menu_visible);
        #[cfg(target_os = "ios")]
        {
            let target = self
                .text_field
                .pan_target(crate::ios_bridge::keyboard_height());
            if self.mobile.keyboard_pan != target {
                self.mobile.keyboard_pan = target;
                self.needs_redraw = true;
            }
        }
        self.sync_ime(window);
    }

    /// What the player used last, see [`text_field::TextField::used`].
    pub fn note_hand(&mut self, by_hand: bool, key: bool) {
        self.text_field.used(by_hand, key);
        if key && !by_hand {
            self.remote_keys.start_over();
        }
    }

    /// Whether the host currently reports a focused text field that the user has not dismissed.
    pub fn text_field_focused(&self) -> bool {
        self.text_field.is_focused()
    }

    /// Marks the current host text field as dismissed so auto-open stays closed until the host
    /// raises a new field.
    pub fn dismiss_text_field(&mut self) {
        self.text_field.put_away();
    }

    /// Stops direct Steam Deck HID IMU/grip emission while a local input overlay (such as the
    /// built-in PC keyboard) owns controller input.
    pub fn pause_deck_imu(&self, pads: &mut Gamepads) {
        pads.set_feedback_allowed(self.rumble_allowed());
        pads.set_deck_imu_sending(false);
    }

    /// Synchronizes local Windows IME suspension with current capture/focus/menu/OSK state.
    pub(super) fn sync_ime(&mut self, window: *mut SDL_Window) {
        self.ime_guard.backend_mut().bind_window(window);
        let want_suspended = ime_guard::should_suspend_ime(
            self.captured,
            self.focused,
            self.menu_visible,
            self.text_field.active(),
            self.audio_only(),
        );
        self.ime_guard.sync(want_suspended);
    }

    /// Whether the optional floating Control Center button is on now: its setting, or the other way
    /// around while the player has [turned](Self::floating_button_turned) it.
    pub fn floating_button_enabled(&self) -> bool {
        self.settings.floating_stream_button != self.floating_button_turned
    }

    /// Whether the floating button stands in for the tap that opens the Control Center, which the
    /// system keeps from Nightjar. With neither tap set to it, the player wants no such way.
    pub fn floating_button_stands_in(&self) -> bool {
        self.taps_kept && finger_taps::actions(&self.settings).opens_control_center()
    }

    /// Whether the stream is currently in Absolute (desktop pointer) mouse mode.
    pub fn is_absolute(&self) -> bool {
        self.absolute
    }

    /// Whether the stream is actively in Captured (relative) mouse mode.
    pub fn is_captured_relative(&self) -> bool {
        self.captured && !self.absolute
    }

    /// Whether the stream currently captures pointer/keyboard input (in relative or absolute mode).
    pub fn is_captured(&self) -> bool {
        self.captured
    }

    /// Whether the player is in this stream's game: as [`Self::is_captured`], but also in a co-op
    /// stream, which leaves mouse and keyboard alone.
    pub fn is_in_game(&self) -> bool {
        self.in_game
    }

    /// Pre-overlay capture state preserved while any capture-releasing overlay is active.
    pub fn pre_overlay_capture(&self) -> Option<bool> {
        self.overlay_capture.pre_overlay_capture()
    }

    /// Updates built-in PC virtual keyboard visibility and applies unified nested-overlay capture
    /// release/restoration so closing VK under an open Control Center never drops the pre-VK
    /// capture state.
    pub fn set_virtual_keyboard_open(&mut self, window: *mut SDL_Window, visible: bool) {
        self.virtual_keyboard_visible = visible;
        if let Some(target) =
            self.overlay_capture
                .set_virtual_keyboard(visible, self.in_game, self.curtain_down())
        {
            self.set_capture(window, target);
        }
    }

    /// Updates Hold-Start radial quick wheel / disconnect countdown visibility and applies unified
    /// nested-overlay capture release/restoration, suspending `DirectMotion` while visible.
    pub fn set_radial_wheel_open(&mut self, window: *mut SDL_Window, visible: bool) {
        let changed = self.radial_wheel_visible != visible;
        self.radial_wheel_visible = visible;
        if let Some(target) =
            self.overlay_capture
                .set_radial_wheel(visible, self.in_game, self.curtain_down())
        {
            self.set_capture(window, target);
        } else if changed && visible {
            self.direct_motion
                .set_active(false, self.settings.mouse_speed);
        }
    }

    /// The question about a USB device is up over the picture: the pointer and the keyboard answer it,
    /// and go back to the PC with it. Controllers play on.
    pub fn set_question_open(&mut self, window: *mut SDL_Window, open: bool) {
        let target = self
            .overlay_capture
            .set_question(open, self.in_game, self.curtain_down());
        if let Some(target) = target {
            self.raise_all_keys();
            self.set_capture(window, target);
        }
    }

    /// Whether the Hold-Start radial quick wheel or disconnect countdown overlay is open.
    pub fn is_radial_wheel_open(&self) -> bool {
        self.radial_wheel_visible
    }

    /// Synchronizes MCP agent banner cursor release (`AwaitingApproval` or relative-mouse
    /// `Active`) with stream capture and `DirectMotion` isolation, remembering prior capture so
    /// dismissing/denying/taking over restores the exact pre-banner capture state.
    pub fn set_agent_banner_capture_release(
        &mut self,
        window: *mut SDL_Window,
        release_capture: bool,
        hard_hold_approval: bool,
    ) {
        self.agent_approval_holds_cursor = hard_hold_approval;
        if release_capture || hard_hold_approval {
            self.close_remote_pointer();
        }
        self.direct_motion.set_banner_pointer_isolated(
            self.agent_approval_holds_cursor || self.agent_banner_pointer_active,
        );
        if let Some(target) = self.overlay_capture.set_agent_banner(
            release_capture,
            self.in_game,
            self.curtain_down(),
        ) {
            self.set_capture(window, target);
        } else if release_capture && hard_hold_approval && self.in_game {
            self.set_capture(window, false);
        }
    }

    /// Marks whether a local mouse/touch/pen sequence initiated on the MCP agent banner is
    /// currently in progress so `DirectMotion` never forwards pointer motion or clicks while the
    /// banner owns the pointer.
    pub fn set_agent_banner_pointer_active(&mut self, active: bool) {
        if self.agent_banner_pointer_active == active {
            return;
        }
        self.agent_banner_pointer_active = active;
        if active {
            self.close_remote_pointer();
        }
        self.direct_motion.set_banner_pointer_isolated(
            self.agent_approval_holds_cursor || self.agent_banner_pointer_active,
        );
        self.direct_motion.set_active(
            self.captured
                && !self.absolute
                && self.focused
                && !self.radial_wheel_visible
                && !self.agent_banner_pointer_active
                && !self.agent_approval_holds_cursor,
            self.settings.mouse_speed,
        );
    }

    /// Updates interactive HUD overlay visibility (virtual keyboard or MCP agent banner)
    /// before presentation so Linux KMS and video-only paths draw and show the overlay plane
    /// even when performance stats, Control Center, and toasts are all off.
    pub fn set_interactive_hud_visible(
        &mut self,
        virtual_keyboard_visible: bool,
        agent_banner_visible: bool,
    ) {
        self.virtual_keyboard_visible = virtual_keyboard_visible;
        self.agent_banner_visible = agent_banner_visible;
    }

    /// Whether any external interactive HUD overlay (virtual keyboard or MCP agent banner) is visible.
    pub fn interactive_hud_visible(&self) -> bool {
        interactive_hud_visible(self.virtual_keyboard_visible, self.agent_banner_visible)
    }

    /// Whether the stream window currently holds input focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Whether local in-stream playback volume / mute controls apply to this stream (works on
    /// every host whenever local audio playback is active).
    pub fn local_audio_available(&self) -> bool {
        !self.audio_only()
            && !self.settings.mute_audio
            && self.facts.role != AppRole::InputOnly
            && self.facts.role != AppRole::RemoteMonitor
    }

    /// Current local stream playback volume gain in `0.0..=1.0`.
    pub fn stream_volume(&self) -> f32 {
        let g = f32::from_bits(self.shared.stream_gain.load(Ordering::Relaxed));
        if g.is_finite() {
            g.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// Sets local stream playback volume gain (`0.0..=1.0`, zero overhead at unity `1.0`).
    pub fn set_stream_volume(&mut self, gain: f32) {
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.shared
            .stream_gain
            .store(clamped.to_bits(), Ordering::Relaxed);
        self.needs_redraw = true;
    }

    /// Whether local stream playback is currently quick-muted.
    pub fn stream_muted(&self) -> bool {
        self.shared.stream_muted.load(Ordering::Relaxed)
    }

    /// Toggles local stream playback quick-mute and shows a subtle confirmation toast on change.
    pub fn set_stream_muted(&mut self, muted: bool) {
        let prev = self.shared.stream_muted.swap(muted, Ordering::Relaxed);
        if prev != muted {
            self.show_toast(tr(if muted {
                MSG_STREAM_AUDIO_MUTED
            } else {
                MSG_STREAM_AUDIO_UNMUTED
            }));
        }
        self.needs_redraw = true;
    }

    pub fn show_toast(&mut self, text: impl Into<String>) {
        self.toast_is_drop = false;
        self.toast = Some((text.into(), Instant::now()));
        self.needs_redraw = true;
    }

    /// Shows `text` below the notice still showing, for as long again, so a notice that comes
    /// right after the start's (the video planes giving up at the first picture) loses neither.
    pub fn add_toast(&mut self, text: impl Into<String>) {
        let text = text.into();
        let joined = joined_toast(
            self.toast
                .as_ref()
                .map(|(shown, at)| (shown.as_str(), at.elapsed())),
            &text,
        );
        self.show_toast(joined);
    }

    /// The window took `size` (its pixels): true when it now stands on another screen, a phone
    /// that folds (iPhone Duo) opened or closed, and the stream should follow it as it follows a
    /// display change ([`Self::display_changed`]). The last picture's place is forgotten, so a
    /// touch before the next picture maps onto the new window instead of the old one.
    pub fn panel_resized(&mut self, size: (u32, u32)) -> bool {
        let before = std::mem::replace(&mut self.panel_size, size);
        let moved = nightjar_policy::panel_follow::is_new_panel(before, size, false);
        if moved {
            eprintln!(
                "nightjar: screen changed {}x{} -> {}x{}",
                before.0, before.1, size.0, size.1
            );
            self.mobile.last_video_rect = None;
            // The picture on screen takes its new place now, also while the PC sends no other.
            self.needs_redraw = true;
        }
        moved
    }

    /// The whole window's pixel size, when the stream started at a part of it: what the next
    /// [`Self::panel_resized`] compares with.
    pub fn set_panel_size(&mut self, size: (u32, u32)) {
        self.panel_size = size;
    }

    /// The TV took or left a 120 Hz mode for this stream (`sdl::tv_mode`): the timing starts over on
    /// the new rate. The stream keeps its size, which was chosen for the screen as it was.
    #[cfg(target_os = "tvos")]
    pub fn output_rate_changed(&mut self, renderer: *mut SDL_Renderer) {
        let pending = self.display_change;
        self.display_changed(renderer);
        self.display_change = pending;
    }

    /// Puts this stream's sync interval and present mode on the swapchain, which the other side of
    /// Split Screen may have set for itself.
    #[cfg(target_os = "linux")]
    pub fn take_swapchain(&mut self, renderer: *mut SDL_Renderer) {
        self.sync_vrr(renderer, true);
    }

    pub fn display_changed(&mut self, renderer: *mut SDL_Renderer) {
        if let Some(warp) = &mut self.frame_warp {
            warp.display_changed();
        }
        // The swapchain's HDR answer may have changed with the display: ask SDL again.
        crate::sdl::forget_swapchain_answers();
        self.phase.reset();
        phase::reset_display_timing();
        self.skipped.restart();
        #[cfg(windows)]
        {
            self.screen_times.new_display();
            self.queued_flip = Default::default();
        }
        #[cfg(target_os = "linux")]
        {
            self.kms_last_flip_us = None;
            self.phase_source_logged = None;
            self.phase_missing_logged = false;
            self.phase_first_miss_us = None;
            self.gamescope_fifo.restart();
            // Re-evaluate live VRR eligibility when the stream moves between fixed-refresh and
            // VRR-capable displays so launching on a fixed panel with VRR enabled in settings can
            // still upgrade to VRR once moved fullscreen onto a VRR display.
            // SAFETY: `renderer` is live on the presenting thread.
            let win = unsafe { SDL_GetRenderWindow(renderer) };
            let display_id = if !win.is_null() {
                // SAFETY: live window.
                unsafe { SDL_GetDisplayForWindow(win) }.0
            } else {
                0
            };
            let capable = if self.settings.vrr && display_id != 0 {
                drm_vrr::display_vrr_capable(display_id, crate::handheld::gamescope())
            } else {
                None
            };
            let was_vrr = self.plan.vrr && self.vrr.display_vrr();
            let eligible = self.vrr.update_for_display_vrr(
                &self.settings,
                capable != Some(false),
                self.plan.packed_modes != 0,
                &mut self.pacer.mode,
                env_flag("NIGHTJAR_VRR_CHECK") != Some(false),
            );
            if eligible != self.plan.vrr {
                self.vrr.sync = if eligible {
                    present::VrrSync::choose(
                        std::env::var("NIGHTJAR_VRR_SYNC").ok().as_deref(),
                        self.settings.vrr_tear_free,
                        false,
                    )
                } else {
                    present::VrrSync::Off
                };
                self.plan.vrr = eligible;
            }
            // A recheck runs only after the next present. Drop the old probe now so the
            // first frame cannot restore pacing from the previous monitor's verdict.
            self.race_probe = None;
            self.glass.reset_timing(session::now_us());
            self.even_refresh.new_display();
            // A fixed panel with V-Sync off and an adaptive one can both use interval 0.
            // SDL must still reselect IMMEDIATE or MAILBOX for the new display.
            if was_vrr != self.vrr.display_vrr() {
                self.sync_vrr(renderer, true);
            }
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            self.macos_display_link = None;
            self.macos_display_link_probed = false;
            self.one_waiting.new_display();
            self.one_waiting_said.restart();
        }
        // A stream that moved to or from an Adaptive-Sync display begins or ends Real VRR.
        #[cfg(target_os = "macos")]
        {
            let follows = self.ask_display_to_follow(renderer);
            self.plan.vrr = self.vrr.update_for_display_vrr(
                &self.settings,
                follows,
                self.plan.packed_modes != 0,
                &mut self.pacer.mode,
                env_flag("NIGHTJAR_VRR_CHECK") != Some(false),
            );
            self.race_probe = None;
        }
        #[cfg(windows)]
        self.texture.release_back_buffers();
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.last_output_size = (0, 0);
        }
        // The landing is the display's: the wait's budget measures it afresh on another one.
        self.scan_tally.forget_landing();
        // Fractional V-Sync's turns count on the old display's refreshes: they start over.
        (self.held_anchor, self.held_clock, self.held_stats) = Default::default();
        self.settle_display();
        // Re-resolve active 3D LUT when the stream window moves to another monitor; if the new
        // display cannot be identified, clear eligibility so it never inherits another monitor's LUT.
        // SAFETY: `renderer` is live on the presenting thread.
        let win = unsafe { SDL_GetRenderWindow(renderer) };
        // A connected monitor of an iPhone or iPad is not SDL's window: no LUT is known for it.
        let resolved_display = if !win.is_null() && !self.on_monitor() {
            // SAFETY: SDL display name is copied immediately before any other SDL call.
            let name = unsafe {
                let raw = SDL_GetDisplayName(SDL_GetDisplayForWindow(win));
                if raw.is_null() {
                    None
                } else {
                    Some(std::ffi::CStr::from_ptr(raw).to_string_lossy().into_owned())
                }
            };
            name.and_then(|name| {
                nightjar_policy::display_profile::DisplayMatcher::new(&name, &name)
            })
        } else {
            None
        };
        if let Some(matcher) = resolved_display {
            self.lut.set_display(matcher.id, matcher.name);
        } else {
            self.lut.set_display(String::new(), String::new());
        }
        self.needs_redraw = true;
        self.send_display_caps(renderer);
    }

    /// Tells a host that asks what this display shows. Straight to the display the video planes,
    /// not the renderer, put HDR out, so a stream calls it again once they are open, and `present`
    /// when they stop.
    pub fn send_display_caps(&mut self, renderer: *mut SDL_Renderer) {
        self.reported_on_planes = self.kms_usable();
        if self.facts.display_caps && self.facts.role != AppRole::InputOnly {
            let caps = crate::sdl::reported_display_caps(
                crate::sdl::display_caps(renderer),
                self.settings.hdr,
                self.reported_on_planes,
                // The calibration is the device's own screen's.
                self.plan.hdr_calibration.filter(|_| !self.on_monitor()),
            );
            let _ = self.session.send(ClientMessage::DisplayCaps(caps));
        }
    }

    /// Display vblank anchor and refresh period for phase lock and the V-Sync host-time grid. On
    /// Linux, resolves KMS flip timestamps and Wayland `wp_presentation` feedback for 1:1 streams
    /// before falling back to EGL/GLX sync control and unprivileged DRM vblank queries, logging
    /// the active source once per stream (or once after 1 s when none is available).
    pub(super) fn display_timing(
        &mut self,
        renderer: *mut SDL_Renderer,
        now_us: u64,
        refresh_hz: f32,
        report_held: u32,
        log_phase: bool,
    ) -> Option<(i64, i64)> {
        #[cfg(target_os = "linux")]
        {
            let resolved = if report_held == 1 {
                phase::glass_phase_timing(self.kms_last_flip_us, None, now_us, refresh_hz)
                    .map(|timing| (timing, phase::TimingSource::KmsFlip))
                    .or_else(|| {
                        self.glass
                            .phase_timing(now_us, refresh_hz)
                            .map(|timing| (timing, phase::TimingSource::WaylandGlass))
                    })
                    .or_else(|| phase::timing_with_source(renderer, refresh_hz))
            } else {
                phase::timing_with_source(renderer, refresh_hz)
            };
            if log_phase {
                match resolved {
                    Some(((_, period_ns), source)) => {
                        self.phase_first_miss_us = None;
                        const SOURCE_LOG_COOLDOWN_US: u64 = 30_000_000;
                        let should_log = match self.phase_source_logged {
                            None => true,
                            Some((prev, at_us)) => {
                                prev != source.label()
                                    && now_us.saturating_sub(at_us) >= SOURCE_LOG_COOLDOWN_US
                            }
                        };
                        if should_log {
                            self.phase_source_logged = Some((source.label(), now_us));
                            self.phase_missing_logged = false;
                            eprintln!(
                                "nightjar: phase lock: display timing from {} ({:.2} ms refresh)",
                                source.label(),
                                period_ns as f64 / 1e6
                            );
                        }
                    }
                    None if self.phase_source_logged.is_none() && !self.phase_missing_logged => {
                        let first = *self.phase_first_miss_us.get_or_insert(now_us);
                        if now_us.saturating_sub(first) >= 1_000_000 {
                            self.phase_missing_logged = true;
                            eprintln!(
                                "nightjar: phase lock: no display timing available on this renderer/display"
                            );
                        }
                    }
                    None => {}
                }
            }
            resolved.map(|(timing, _)| timing)
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            let _ = log_phase;
            let _ = now_us;
            if let Some(timing) = self.display_link_refresh(renderer) {
                return Some(timing);
            }
            phase::timing(renderer, refresh_hz, report_held, &mut self.held_anchor)
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )))]
        {
            let _ = (now_us, log_phase);
            phase::timing(renderer, refresh_hz, report_held, &mut self.held_anchor)
        }
    }

    pub fn server_command(&mut self, index: usize) {
        if self.command.blocked(Instant::now()) {
            self.show_toast(tr("Wait one second between PC commands."));
            return;
        }
        let Some(name) = self.facts.server_commands.get(index).cloned() else {
            return;
        };
        let client = lock(&self.shared.host_client)
            .clone()
            .expect("connected HTTP client");
        let shared = self.shared.clone();
        self.command.validating = true;

        std::thread::spawn(move || {
            let result = client.server_info_https().map_err(|e| e.to_string()).and_then(|info| {
                if !info.capabilities.has(Feature::ServerCommands)
                    || info.server_commands.get(index) != Some(&name) {
                    return Err("The command changed or permission was denied. Reconnect to refresh the PC commands.".into());
                }
                Ok(if info.capabilities.one_byte_server_commands() {
                    vec![index as u8]
                } else { vec![index as u8, 0, 0, 0] })
            });
            shared.notify(Notice::ServerCommand(result));
        });
    }

    /// Asks the host for its hardware readings on a worker; the answer comes back as a notice.
    fn request_hardware(&self, generation: u32) {
        let client = lock(&self.shared.host_client)
            .clone()
            .expect("connected HTTP client");
        let capabilities = self.plan.info.capabilities.clone();
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let result = client.hardware_metrics(&capabilities);
            shared.notify(Notice::HardwareMetrics { generation, result });
        });
    }
}

#[derive(Default)]
struct CommandGate {
    validating: bool,
    sent: Option<Instant>,
}

impl CommandGate {
    fn blocked(&self, now: Instant) -> bool {
        self.validating
            || self
                .sent
                .is_some_and(|at| now.duration_since(at) < Duration::from_secs(1))
    }

    fn finished(&mut self, sent: Option<Instant>) {
        self.validating = false;
        if sent.is_some() {
            self.sent = sent;
        }
    }
}

#[test]
fn command_cooldown_starts_after_validation_and_send() {
    let press = Instant::now();
    let mut gate = CommandGate {
        validating: true,
        sent: None,
    };
    assert!(gate.blocked(press));
    gate.finished(Some(press + Duration::from_millis(900)));
    assert!(gate.blocked(press + Duration::from_millis(1100)));
    assert!(!gate.blocked(press + Duration::from_millis(1900)));
}

#[cfg(test)]
mod hevc_test_support;
#[cfg(test)]
mod macos_vt_tests;
#[cfg(test)]
mod tests;
