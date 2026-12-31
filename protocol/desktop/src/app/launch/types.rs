//! Launch configuration helpers, stream-kind enums and app-list target resolution.

use super::super::*;

pub(crate) fn input_only_launch(
    audio: Option<stream::AudioOnly>,
    role: nightjar_core::http::AppRole,
) -> bool {
    audio.is_some() || role == nightjar_core::http::AppRole::InputOnly
}

/// A session whose picture nobody sees (input only, microphone only): the plainest stream, and
/// nothing that needs the GPU renderer (Linux would switch to it, or refuse with OpenGL set).
pub(crate) fn input_only_settings(settings: &mut config::Settings) {
    settings.hdr = false;
    (settings.prefer_yuv444, settings.sdr_10bit) = (false, false);
    (settings.upscaling, settings.frame_warp) = (config::Upscaling::Bilinear, false);
    (settings.motion_cover, settings.frame_generation) = (false, config::FrameGeneration::Off);
    settings.codec = config::CodecPreference::H264;
    settings.width = 1280;
    settings.height = 720;
    settings.fps = 60;
}

/// Input-only on a PC without its own mode: the smallest stream every host takes, as on Android.
/// It leaves the PC's display mode and its speakers alone: no virtual display or VRR, and the
/// PC keeps playing its sound.
pub(crate) fn small_stream(settings: &mut config::Settings) {
    use nightjar_policy::launch::{SMALL_BITRATE_KBPS, SMALL_FPS, SMALL_HEIGHT, SMALL_WIDTH};
    (
        settings.width,
        settings.height,
        settings.fps,
        settings.bitrate_kbps,
    ) = (SMALL_WIDTH, SMALL_HEIGHT, SMALL_FPS, SMALL_BITRATE_KBPS);
    settings.audio = config::AudioChannels::Stereo;
    (
        settings.virtual_display,
        settings.vrr,
        settings.play_audio_on_host,
    ) = (false, false, true);
    // Nothing is shown, so nothing is offered beyond plain 4:2:0 or said about it, or scaled.
    (settings.prefer_yuv444, settings.sdr_10bit) = (false, false);
    (settings.upscaling, settings.frame_warp) = (config::Upscaling::Bilinear, false);
    (settings.motion_cover, settings.frame_generation) = (false, config::FrameGeneration::Off);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChromaRetry {
    /// The host refused packed color after launch. Explain that refusal once.
    HostRefused(u64),
    /// The renderer changed after local fallback. Keep its notice and probe on that renderer.
    PlainProbe(u64),
}

/// Match the settings the renderer can actually draw, keeping the saved preference intact.
// Linux and macOS check for missing GPU features before launch.
#[cfg(unix)]
pub(crate) fn plain_planes(
    mut request: config::Settings,
    planned: impl FnOnce(&config::Settings) -> bool,
) -> bool {
    request.prefer_yuv444 = false;
    planned(&request)
}

/// Formats to check on a launch that will actually set up a video decoder.
#[cfg(target_os = "linux")]
pub(crate) fn native_probe_formats(
    input_only: bool,
    settings: &config::Settings,
    host_modes: u32,
    decodable: u32,
) -> Option<u32> {
    (!input_only)
        .then(|| stream::plain_formats(settings.codec, settings.hdr, host_modes, decodable))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn only_video_launches_request_an_automatic_h264_check() {
    use nightjar_core::http::AppControl;
    use nightjar_core::sdp::VIDEO_FORMAT_H264;
    use stream::AudioOnly::{Microphone, Speakers};

    let mut app = super::audio_only_app(Microphone);
    for (audio, control, small, expected) in [
        (Some(Microphone), AppControl::None, false, None),
        (Some(Speakers), AppControl::None, false, None),
        (None, AppControl::Input, false, None),
        (None, AppControl::None, true, None),
        (None, AppControl::None, false, Some(VIDEO_FORMAT_H264)),
        (None, AppControl::Monitor, false, Some(VIDEO_FORMAT_H264)),
    ] {
        app.control = control;
        let mut settings = config::Settings {
            codec: config::CodecPreference::H264,
            native_decoding: config::NativeDecoding::Automatic,
            ..Default::default()
        };
        let input_only = input_only_launch(audio, app.role(small));
        if input_only {
            input_only_settings(&mut settings);
        }
        if small {
            small_stream(&mut settings);
        }
        if let Some(direction) = audio {
            audio_only_settings(&mut settings, direction);
        }
        assert_eq!(settings.native_decoding, config::NativeDecoding::Automatic);
        assert_eq!(
            native_probe_formats(input_only, &settings, 0, u32::MAX),
            expected,
            "{audio:?}, {control:?}, small={small}",
        );
    }
}

/// The decoder, formats and whether HEVC Main can try KMS planes.
pub(crate) type ProbeKey = (Hardware, u32, bool);

pub(crate) fn base_probe_key(hardware: Hardware, wanted: u32, kms_planes: bool) -> ProbeKey {
    let planes = kms_planes && wanted & nightjar_core::sdp::VIDEO_FORMAT_H265 != 0;
    (hardware, wanted, planes)
}

pub(crate) fn plane_probe_changed(key: ProbeKey, final_planes: bool) -> bool {
    key.0 != Hardware::None && key != base_probe_key(key.0, key.1, final_planes)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn losing_full_chroma_probes_the_final_hevc_plane_path() {
    use nightjar_core::sdp::VIDEO_FORMAT_H265;
    let request = config::Settings {
        prefer_yuv444: true,
        upscaling: config::Upscaling::Bilinear,
        frame_warp: false,
        ..Default::default()
    };
    let gl = |s: &config::Settings| stream::kms_scanout::renderer_work(s).is_none();
    assert!(!gl(&request));
    let left_out = full_chroma::gpu_check(&request, |_| Some("OpenGL".into())).unwrap();
    assert!(left_out);
    let final_planes = plain_planes(request.clone(), gl);
    assert!(final_planes);
    let key = |planes| {
        base_probe_key(
            Hardware::Auto(std::ptr::null_mut(), None),
            VIDEO_FORMAT_H265,
            planes,
        )
    };
    // Explicit OpenGL probes plain HEVC immediately. Automatic switching off the GPU
    // after a failed packed probe must discard the incompatible result exactly once.
    assert!(!plane_probe_changed(key(final_planes), final_planes));
    assert!(plane_probe_changed(key(false), final_planes));
    assert!(!plain_planes(
        config::Settings {
            frame_warp: true,
            ..request
        },
        gl
    ));
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn prime_probe_cache_tracks_plane_eligibility_only_for_hevc_main() {
    use nightjar_core::sdp::{VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10};
    let hardware = Hardware::Auto(std::ptr::null_mut(), None);
    let key = |format, planes| base_probe_key(hardware, format, planes);
    let cached = Some(CachedBaseProbe {
        key: key(VIDEO_FORMAT_H265, true),
        result: stream::color_probe::Base::software(),
        sticky: true,
    });
    assert!(peek_base_probe(&cached, key(VIDEO_FORMAT_H265, false)).is_none());
    assert_eq!(
        key(VIDEO_FORMAT_H265_MAIN10, true),
        key(VIDEO_FORMAT_H265_MAIN10, false)
    );
}

/// Cached result of `color_probe::probe_base`. A transient V4L2 M2M failure (Nightjar #77) is
/// kept only for the launch that ran the probe (`sticky == false`) and cleared on consumption so
/// later launches probe again instead of locking out HEVC for the rest of the run.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CachedBaseProbe {
    pub(crate) key: ProbeKey,
    pub(crate) result: stream::color_probe::Base,
    pub(crate) sticky: bool,
}

/// Whether `probe_base`'s result should stay cached across future launches.
pub(crate) fn base_probe_sticky(key: ProbeKey, found: &stream::color_probe::Base) -> bool {
    let (hardware, wanted, _) = key;
    if wanted & !found.decodable == 0 {
        return true;
    }
    let v4l2_label = Hardware::V4l2m2m.label();
    let v4l2_transient = (hardware == Hardware::V4l2m2m || found.reason.contains(v4l2_label))
        && found.reason.contains("made no picture");
    !v4l2_transient
}

/// Peeks the cached base probe for `key` without consuming a one-shot (`!sticky`) entry yet, so
/// an intermediate probe (e.g. `ProbeWork::Packed`) on the same launch does not re-run
/// `ColorAndBase`. Call [`consume_non_sticky_base_probe`] once `launch_ready` commits the launch.
pub(crate) fn peek_base_probe(
    cache: &Option<CachedBaseProbe>,
    key: ProbeKey,
) -> Option<stream::color_probe::Base> {
    cache
        .as_ref()
        .filter(|entry| entry.key == key)
        .map(|entry| entry.result.clone())
}

/// Clears a one-shot (`!sticky`) base probe entry for `key` once the triggering launch commits,
/// recording the retry so a second identical failure stays cached instead of re-probing forever.
pub(crate) fn consume_non_sticky_base_probe(
    cache: &mut Option<CachedBaseProbe>,
    retried: &mut Option<ProbeKey>,
    key: ProbeKey,
) {
    if cache
        .as_ref()
        .is_some_and(|entry| entry.key == key && !entry.sticky)
    {
        *cache = None;
        *retried = Some(key);
    }
}

/// Whether a start goes on waiting for the window's HDR report: while it can still come, until
/// the deadline its first call sets in `wait`.
pub(crate) fn hdr_wait_goes_on(wait: &mut Option<Instant>, now: Instant, may_come: bool) -> bool {
    let deadline = *wait.get_or_insert(now + sdl::WINDOW_HDR_REPORT_WAIT);
    may_come && now < deadline
}

/// `probe`'s answer for `hardware`, from `cache` when it was the last decoder checked.
#[cfg(test)]
pub(crate) fn probed_once<K: PartialEq, T: Clone>(
    cache: &mut Option<(K, T)>,
    hardware: K,
    probe: impl FnOnce() -> T,
) -> T {
    match cache {
        Some((probed, result)) if *probed == hardware => result.clone(),
        _ => cache.insert((hardware, probe())).1.clone(),
    }
}

/// One pending check of who is already playing. Cancelling dismisses the selection
/// immediately, even when the player starts the same game again before the reply.
#[derive(Default)]
pub(crate) struct SelectRead {
    token: u64,
    target: Option<(u64, i32)>,
}

impl SelectRead {
    pub(crate) fn begin(&mut self, host: u64, app: i32) -> u64 {
        self.token = self.token.wrapping_add(1);
        self.target = Some((host, app));
        self.token
    }

    pub(crate) fn target(&self) -> Option<(u64, i32)> {
        self.target
    }

    pub(crate) fn cancel(&mut self) {
        self.target = None;
    }

    pub(crate) fn answered(&mut self, token: u64, host: u64, app: i32) -> bool {
        if self.token != token || self.target != Some((host, app)) {
            return false;
        }
        self.cancel();
        true
    }
}

/// A stream start the PIN lock holds until the PIN is entered.
pub(crate) enum PinPending {
    Launch {
        host: u64,
        app: i32,
        resume: bool,
        kind: LaunchKind,
        from: LaunchFrom,
    },
    QuitAndLaunch {
        host: u64,
        app: i32,
        named: Option<i32>,
        target: Option<nightjar_core::http::native_api::session::GameTarget>,
    },
    /// Continue here's press, and with it the stream start it leads to.
    ContinueHere { host: u64, app: i32 },
    /// Split screen's start, at the PC of this side.
    Split {
        setup: Box<split::SplitSetup>,
        side: usize,
    },
}

/// What the player chose in a stream that a card leads back to: the start it makes builds its settings
/// anew, from the main ones and the PC's, game's and profile's.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StreamKept {
    pub(crate) muted: bool,
    /// None for a start that never showed a stream.
    pub(crate) menu: Option<stream::MenuSettings>,
}

impl StreamKept {
    pub(crate) fn of(plan: &LaunchPlan) -> Self {
        Self {
            muted: plan.microphone_muted,
            menu: plan
                .reconnecting
                .then(|| stream::MenuSettings::of(&plan.settings)),
        }
    }

    /// After `plan`'s start failed: one that never showed a stream leaves what the player chose in
    /// the stream before it.
    pub(crate) fn after(self, plan: &LaunchPlan) -> Self {
        let now = Self::of(plan);
        Self {
            menu: now.menu.or(self.menu),
            ..now
        }
    }
}

/// What asked for a launch. The log names it, so it shows what had the PC start or replace a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchFrom {
    /// A tile, Continue playing or Resume in the launcher.
    Launcher,
    /// An explicit retry from the failed start's card, still subject to the PIN.
    Retry,
    /// The launcher's prompt to quit the running app and start this one.
    Replace,
    /// `--autostream`.
    Autostream,
    /// A `--host` command line.
    CommandLine,
}

impl LaunchFrom {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            LaunchFrom::Launcher => "launcher",
            LaunchFrom::Retry => "launcher, retry",
            LaunchFrom::Replace => "launcher, quit and start",
            LaunchFrom::Autostream => "autostream",
            LaunchFrom::CommandLine => "command line",
        }
    }
}

/// The packed picture is twice the stream's height: past the decoder's largest, that mode goes,
/// and the start says why when none is left (`linux_diagnosis::packed_offer`).
#[cfg(target_os = "linux")]
pub(crate) fn packed_modes_that_fit(
    hardware: Hardware,
    modes: u8,
    (width, height): (u32, u32),
) -> (u8, Option<String>) {
    linux_diagnosis::packed_offer(hardware, modes, width, height)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn packed_modes_that_fit(
    _hardware: Hardware,
    modes: u8,
    _size: (u32, u32),
) -> (u8, Option<String>) {
    (modes, None)
}

/// What a launch starts besides an ordinary stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchKind {
    Stream,
    /// Input-only through a small ordinary stream, on a PC without its own mode.
    SmallInputOnly,
    /// A one-way audio session with no app to start or resume.
    AudioOnly(stream::AudioOnly),
    /// A resume of the game the PC runs, also another device's (`LaunchPlan::join`).
    JoinRunning,
}

impl LaunchKind {
    /// The kind of a start a plan made: a join, input only through a small stream, audio
    /// only, else an ordinary stream.
    pub(crate) fn of_plan(
        join: bool,
        small_stream_input_only: bool,
        audio_only: Option<stream::AudioOnly>,
    ) -> Self {
        if let Some(direction) = audio_only {
            LaunchKind::AudioOnly(direction)
        } else if small_stream_input_only {
            LaunchKind::SmallInputOnly
        } else if join {
            LaunchKind::JoinRunning
        } else {
            LaunchKind::Stream
        }
    }

    pub(crate) fn log_suffix(self) -> &'static str {
        match self {
            LaunchKind::Stream => "",
            LaunchKind::SmallInputOnly => ", input only through a small stream",
            LaunchKind::AudioOnly(stream::AudioOnly::Microphone) => ", microphone only",
            LaunchKind::AudioOnly(stream::AudioOnly::Speakers) => ", speakers only",
            LaunchKind::JoinRunning => ", joining the running game",
        }
    }

    /// Stream here too: a game selected by its tile launches beside the running one as it always
    /// did; a resume would stop here, since the PC reports the game to its owner only.
    pub(crate) fn stream_here_too(resume: bool) -> Self {
        if resume {
            LaunchKind::JoinRunning
        } else {
            LaunchKind::Stream
        }
    }
}

/// What a start does once the PC answered who plays.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SelectStep {
    /// Another device plays this game: "X is playing on Y", with this title and device.
    Ask(String, String),
    Join,
    Start,
}

pub(crate) fn select_step(
    resume: bool,
    too: bool,
    playing: Option<(String, String)>,
    press_failed: bool,
) -> SelectStep {
    if resume
        && nightjar_policy::continue_here::joins_after_read(too, playing.is_some(), press_failed)
    {
        return SelectStep::Join;
    }
    match playing {
        Some((name, device)) => SelectStep::Ask(name, device),
        None => SelectStep::Start,
    }
}

/// Only change the settings for this launch. Keep the PC on its current output.
pub(crate) fn audio_only_settings(settings: &mut config::Settings, direction: stream::AudioOnly) {
    settings.microphone = direction == stream::AudioOnly::Microphone;
    if direction == stream::AudioOnly::Speakers {
        settings.mute_audio = false;
        settings.mute_on_focus_loss = false;
    }
    settings.virtual_display = false;
    settings.host_display = config::HostDisplay::HostDefault;
    settings.vrr = false;
    settings.controllers = false;
    settings.play_audio_on_host = true;
    settings.clipboard_sync = false;
    settings.no_usb_devices = true;
}

/// An audio-only launch names no app, and the PC starts none.
pub(crate) const AUDIO_ONLY_APP_ID: i32 = 0;

pub(crate) fn launch_line(from: LaunchFrom, app_id: i32, resume: bool, busy: bool) -> String {
    format!(
        "launch from {}: app {app_id}{}{}",
        from.as_str(),
        if resume { ", resume" } else { "" },
        if busy {
            ", ignored: another stream is starting"
        } else {
            ""
        }
    )
}

pub(crate) use crate::hosts_model::LaunchApp;
#[cfg(test)]
pub(crate) use crate::hosts_model::launch_app;

/// What a launch starts on this PC (`hosts_model::launch_target`).
pub(crate) fn launch_target(host: &hosts::Host, app_id: i32, resume: bool) -> LaunchApp {
    crate::hosts_model::launch_target(&host.ui_view(), app_id, resume)
}

/// A failed read would otherwise keep failing immediately from the cache. Only reread on
/// an explicit retry, once after the PIN, and only if this launch actually needs the list.
pub(crate) fn retry_needs_apps(
    host: &hosts::Host,
    app: i32,
    resume: bool,
    kind: LaunchKind,
) -> bool {
    matches!(kind, LaunchKind::Stream | LaunchKind::SmallInputOnly)
        && matches!(host.apps, Apps::Failed(_))
        && matches!(launch_target(host, app, resume), LaunchApp::Failed(_))
}

/// Starts reading the list a launch waits for; false when no read could start.
pub(crate) fn read_list_for_launch(hosts: &mut Hosts, host: u64) -> bool {
    hosts.load_apps(host);
    matches!(hosts.get(host).map(|h| &h.apps), Some(Apps::Loading))
}

/// How long away wake keeps the wake wait open after the relay reports the PC awake while
/// `Hosts::poll_one` confirms `Reach::Online`.
pub(crate) const WAKE_RELAY_POLL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Active away-wake UI state tracked while waiting on a relay or post-Awake poll confirmation.
#[derive(Default)]
pub(crate) struct AwayWakeUi {
    pub(crate) active: bool,
    pub(crate) status: String,
    pub(crate) awake_until: Option<Instant>,
}

impl AwayWakeUi {
    pub(crate) fn clear(&mut self) {
        self.active = false;
        self.status.clear();
        self.awake_until = None;
    }

    pub(crate) fn begin(&mut self, status: String) {
        self.active = true;
        self.status = status;
        self.awake_until = None;
    }

    pub(crate) fn mark_awake(&mut self, status: String, deadline: Instant) {
        self.active = true;
        self.status = status;
        self.awake_until = Some(deadline);
    }
}
