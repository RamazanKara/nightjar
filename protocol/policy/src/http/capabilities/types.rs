//! Core capability enums, permission masks, and parsed serverinfo [`Evidence`].

use rubylight_native_api::usb::UsbHostState;

/// The host software, for labels and wire-format quirks. Never gates a feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    GameStream,
    Sunshine,
    Apollo,
    Vibepollo,
    Rubylight,
    Unknown,
}

/// Something a host can offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    Permissions,
    OtpPairing,
    Clipboard,
    ServerCommands,
    AppUuids,
    LaunchByUuid,
    VirtualDisplay,
    VirtualDisplayHdr,
    HostDisplayModes,
    /// The device sets its virtual display's Windows scale (`rlDisplayScale`,
    /// `DisplayScaleVersion`); older Rubylight hosts ignore it.
    DisplayScale,
    FractionalRefresh,
    HostVrr,
    RuntimeBitrate,
    PyroWave,
    PyroWaveRecords,
    PyroWaveBandwidthProbe,
    HardwareMetrics,
    NetworkPath,
    FrameLimiterStatus,
    ControllerPreparation,
    RemoteSessionTiles,
    HostConfirmsReplacement,
    HostTiming,
    WebUi,
    CursorShape,
    /// Automatic mouse mode (`CursorShapeVersion` 3): the host reports its cursor's state, so the
    /// client switches between captured and desktop-pointer input on its own.
    AutomaticMouse,
    /// Frame Warp (0x5543 to 0x5546 and 0x5549, `FrameWarpProtocol` 2): the host learns each
    /// game's camera response and tags frames, so the client can shift pictures by input still in
    /// flight. A host that lists only the older `FrameWarpVersion` runs a Frame Warp this client no
    /// longer speaks: [`Reason::UpdateHost`].
    FrameWarp,
    /// Motion cover (0x5559, `MotionCoverVersion`): the host sends how the camera moved from each
    /// picture to the next, so the last whole one can keep moving while pictures are missing.
    MotionCover,
    /// The Rubylight native API (`/api/native/v1`): library, session actions, Radeon state.
    NativeApi,
    /// Sleep PC (`/power-actions/v1`, Vibepollo's wire format): suspend an idle host.
    Sleep,
    /// Upload files to the host (`/api/native/v1/files`). Known only after
    /// [`super::HostCapabilities::with_native`]: gate the UI on [`super::HostCapabilities::has`],
    /// never `may_have`, which is true before the native API answered.
    FileUpload,
    /// List and download the host's files. Known only after [`super::HostCapabilities::with_native`];
    /// gate it like `FileUpload`.
    FileDownload,
    /// Dolby Vision profile 8.1, 8.4 or 10.1 (`HdrFormats`, `rubylight_protocol::hdr`).
    DolbyVision,
    /// HLG HDR (`HdrFormats`).
    Hlg,
    /// The client picks the video FEC (`rlFecPercentage`) and sends FEC reports (0x5539).
    ClientFec,
    /// `GET /bandwidth-probe` (`BandwidthProbeVersion`).
    BandwidthProbe,
    /// USB device forwarding (native `usb`). Known only after [`super::HostCapabilities::with_native`].
    UsbForwarding,
    /// PCM, AC3 or E-AC3 audio instead of Opus (`AudioCodecs`).
    AudioPassthrough,
    /// 12-channel 7.1.4 audio (`AudioLayouts`).
    Surround714,
    /// The host raises and lowers the keyboard with an IME context (0x553B).
    TextInput,
    /// The host takes this device's keyboard layout (0x553E).
    ClientKeyboardLayout,
    /// Pen barrel roll (input 0x5500000B).
    PenBarrelRoll,
    /// Controller identities (input 0x55000080) and the C button: the host
    /// can give a Switch 2 Pro Controller its own pad.
    ControllerIdentity,
    /// Pipeline frame rates for the overlay (0x553D).
    PipelineRates,
    /// Dual screen mode (`SecondScreenVersion`): the host keeps a device's second stream
    /// (`rlSecondScreen=1`) beside its first. Any other host takes it for the first stream
    /// starting again and drops that one.
    SecondScreen,
    /// PNG clipboard (native `clipboard.image`). Known only after
    /// [`super::HostCapabilities::with_native`].
    ImageClipboard,
    /// Shared folders (native `folders`). Known only after [`super::HostCapabilities::with_native`].
    SharedFolders,
    /// Nucleus Co-op sessions to list and join (native `coop`). Known only after
    /// [`super::HostCapabilities::with_native`]. Whether this device may take a free slot is per session.
    Coop,
    /// Microphone-only sessions (native `session.mic_only`): the PC hears this device's
    /// microphone and nothing else. Known only after [`super::HostCapabilities::with_native`], and
    /// only for a device with the launch permission.
    MicOnly,
    /// Receive the PC's sound without video, microphone or input.
    SpeakersOnly,
    /// Moving the running game's stream to this device (`POST /session/continue-here`).
    ContinueHere,
    /// Play over the internet (`RustHostInternetPlayVersion`): the host publishes rendezvous
    /// records for its paired devices and answers hole punches (`/internet-play/v1`).
    InternetPlay,
    /// Restart PC (`power.restart` in native features). Known only after [`super::HostCapabilities::with_native`].
    PcRestart,
    /// Shut down PC (`power.shutdown` in native features). Known only after [`super::HostCapabilities::with_native`].
    PcShutdown,
    /// Hibernate PC (`power.hibernate` in native features, reusing `allow_sleep`). Known only after [`super::HostCapabilities::with_native`].
    PcHibernate,
    /// Install the host's pending update (`update` in native features, with Host control).
    HostUpdate,
    /// Devices waiting to pair, approved from here (`pairing.approve` in native features).
    PairingApprove,
    /// Quick Suspend (`QuickSuspendVersion` and native `session.quick_suspend`): the host pauses
    /// the running game's processes and resumes them later, from this or another device. Both
    /// appear only while the host's `quick_suspend` setting is on; known only after
    /// [`super::HostCapabilities::with_native`], and only with Launch or Host control.
    QuickSuspend,
    /// The dedicated guarded launch route, never an ordinary replacement.
    PauseAndPlay,
    /// Native Quit with an explicit foreground launch and both grants.
    TargetedQuit,
    /// Restore display and audio only for the confirmed foreground game.
    TargetedEnd,
    /// Stream DVR (0x554A): save the last seconds of the stream as a clip on the host PC, or
    /// record it. Needs `StreamDvrVersion` 1 in serverinfo and `stream.dvr` in the native
    /// features, so it is known only after [`super::HostCapabilities::with_native`]. Whether
    /// the replay buffer runs for a stream travels in the stream's DVR state.
    StreamDvr,
    /// Waking this PC from away through an always-on paired device on its network
    /// (`AwayWakeRelayVersion`, and `wake.relay` in native features with the launch permission
    /// or Host control). Known only after [`super::HostCapabilities::with_native`].
    AwayWakeRelay,
    /// Stream Doctor 2.0 (native `stream.doctor_v2`): the host names which of its stages lost
    /// this stream's time and steps its bitrate down for this stream on request. Known only
    /// after [`super::HostCapabilities::with_native`], and only with View or Launch.
    StreamDoctorV2,
    /// Launch curtain (`LaunchCurtainVersion`, or native `session.launch_curtain`): a launch may
    /// ask with `rlLaunchCurtain=1` for the start's state (0x5548), so the client keeps its own
    /// screen over the stream until the game's window is in front. Only while the host's
    /// `launch_curtain` setting is on.
    LaunchCurtain,
    /// Check whether an imminent Auto stream fits the selected path.
    AutoRateCheck,
    /// Host Hub Sync (native `hub.sync`): profiles, input decks, cover ETags, and host override summaries.
    HubSync,
    /// Couch Party Audio (`PartyAudioVersion` 1, the version this client parses, and native
    /// `audio.party`): per-device game/voice
    /// balance, ducking, per-guest pan/mute, and owner PC speaker mirroring over `0x554C`.
    PartyAudio,
    /// GF(2^16) Leopard-RS video FEC (`FecGf16Version >= 1`): wider blocks for high-bitrate frames.
    Gf16Fec,
    /// Lossless 16/24-bit Hi-Res PCM audio (`AudioHiResPcmVersion` 1).
    HiResPcm,
    /// Loss-gated repeated-packet audio redundancy (`AudioHiResPcmVersion` 1).
    AudioRedundancy,
    /// Certificate-fingerprint-bound SPAKE2 PIN pairing (`PairingPakeVersion >= 1`).
    PakePairing,
    /// ChaCha20-Poly1305 session cipher (`SessionCiphers & 2`).
    ChaChaCipher,
    /// Authenticated AEAD audio and microphone datagrams (`SessionCiphers & 4`).
    AeadAudio,
    /// Client-acknowledged long-term reference frames (`LtrAckVersion >= 1`, `rlLtrAck=1`).
    AckedLtr,
    /// Numbered input repeated in every direct datagram (`InputRepeatVersion >= 1`,
    /// `rlInputRepeat=1`).
    InputRepeat,
    /// Client-calibrated HDR display luminance volume (`HdrCalibrationVersion >= 1`,
    /// `rlHdrMinMillinits`, `rlHdrPeakNits`, `rlHdrMaxFallNits`).
    HdrCalibration,
    /// Per-game emulated controller override (`GamepadOverrideVersion >= 1`, `rlGamepad`).
    GamepadOverride,
    /// Paired Work controller workspace sync (`workstation.workspaces.v1`): a host whose
    /// native API lists the feature and whose live native permissions include View streams.
    /// Gaming grants alone never enable it. Known only after
    /// [`super::HostCapabilities::with_native`].
    WorkstationWorkspaces,
    /// Paired Work session control (`workstation.control.v1`): the seven `/workstation/*`
    /// routes (status, session, viewers, displays, apps, manage, browser) for a device with
    /// a live Work grant (view or control) and a registered, verified provider. Gaming
    /// grants alone never enable it. Known only after [`super::HostCapabilities::with_native`].
    WorkstationControl,
    WorkstationDesktopInput,
    /// Pre-pairing guidance copy for this host's console (`PairingGuide` 1): informational
    /// only, with no permission, endpoint or authority. Available even unpaired solely from
    /// the explicit known serverinfo version; absent, malformed or newer fields stay generic.
    PairingGuide,
    /// Opt-in Wi-Fi radio keep-awake (`WifiKeepAwakeVersion >= 1`, `x-rl-video.wifiKeepAwake`).
    WifiKeepAwake,
    /// Physical monitor privacy curtain (`session.privacy_curtain` in native features): read and
    /// toggle the host's physical monitor privacy curtain (`off` / `blank` / `poster`). Known
    /// only after [`super::HostCapabilities::with_native`], and only with View or Launch.
    PrivacyCurtain,
    /// Live mid-stream monitor switching (`session.monitor_switch` in native features): list
    /// active host displays and move the caller's eligible stream between them. Known only after
    /// [`super::HostCapabilities::with_native`], and only with View or Launch.
    MonitorSwitch,
    /// Naming the monitor a stream starts on (`session.launch_monitor` in native features): list
    /// the PC's monitors before a launch and send one with it. Known only after
    /// [`super::HostCapabilities::with_native`], and only with Launch.
    LaunchMonitor,
    /// Lossless Scaling's generated frames for the running game (`session.frame_generation` in
    /// native features): listed only while the PC has Lossless Scaling, with View or Launch.
    FrameGeneration,
    /// Stream DVR clip download (`stream.dvr.download` in native features): stream saved MP4
    /// clips from `GET /dvr/clips/{id}/content` with RFC-9110 byte ranges. Known only after
    /// [`super::HostCapabilities::with_native`], and only with View or Launch.
    DvrDownload,
    /// Host AI agent safety HUD and remote human-supervision controls (`workstation_agent` in
    /// native features): read live agent state and run `approve`/`deny`/`pause`/`takeover`/`reset`
    /// over paired HTTPS. Known only after [`super::HostCapabilities::with_native`], and only
    /// with View, Launch, or Host control.
    WorkstationAgent,
    /// A game's waiting or running update (`library.updates` in native features): the library
    /// says it, and `POST /library/update` asks the store to start it. Known only after
    /// [`super::HostCapabilities::with_native`], and only with Launch.
    GameUpdates,
    /// A foldable's other screen (`ScreenChangeVersion` 1, `rlScreenChange=1`, control message
    /// 0x555E): the host's virtual display takes the size of the screen the device is used on.
    /// Only Android asks for it.
    ScreenChange,
    /// An opted-in stream hears when it should refresh its guest list.
    GuestsChanged,
    /// The PC renders surround for headphones (native `audio.headphone_surround`) and takes the
    /// launch's choice of it (`audioHeadphoneSurround`), which a host reads as long as it lists
    /// the feature.
    HeadphoneSurround,
    /// GuestLaunchVersion 1 applies the guest policy to the resolved app,
    /// including a launch that supplies only the app UUID.
    GuestLaunch,
    /// Host reports its system VPN addresses (`VpnAddresses`) in paired `/serverinfo`.
    VpnAddresses,
}

impl Feature {
    pub const ALL: [Feature; 95] = [
        Feature::Permissions,
        Feature::OtpPairing,
        Feature::Clipboard,
        Feature::ServerCommands,
        Feature::AppUuids,
        Feature::LaunchByUuid,
        Feature::VirtualDisplay,
        Feature::VirtualDisplayHdr,
        Feature::HostDisplayModes,
        Feature::DisplayScale,
        Feature::FractionalRefresh,
        Feature::HostVrr,
        Feature::RuntimeBitrate,
        Feature::PyroWave,
        Feature::PyroWaveRecords,
        Feature::PyroWaveBandwidthProbe,
        Feature::HardwareMetrics,
        Feature::NetworkPath,
        Feature::FrameLimiterStatus,
        Feature::ControllerPreparation,
        Feature::RemoteSessionTiles,
        Feature::HostConfirmsReplacement,
        Feature::HostTiming,
        Feature::WebUi,
        Feature::CursorShape,
        Feature::AutomaticMouse,
        Feature::FrameWarp,
        Feature::MotionCover,
        Feature::NativeApi,
        Feature::Sleep,
        Feature::FileUpload,
        Feature::FileDownload,
        Feature::DolbyVision,
        Feature::Hlg,
        Feature::ClientFec,
        Feature::BandwidthProbe,
        Feature::UsbForwarding,
        Feature::AudioPassthrough,
        Feature::Surround714,
        Feature::TextInput,
        Feature::ClientKeyboardLayout,
        Feature::PenBarrelRoll,
        Feature::ControllerIdentity,
        Feature::PipelineRates,
        Feature::SecondScreen,
        Feature::ImageClipboard,
        Feature::SharedFolders,
        Feature::Coop,
        Feature::MicOnly,
        Feature::SpeakersOnly,
        Feature::ContinueHere,
        Feature::InternetPlay,
        Feature::PcRestart,
        Feature::PcShutdown,
        Feature::PcHibernate,
        Feature::HostUpdate,
        Feature::PairingApprove,
        Feature::QuickSuspend,
        Feature::PauseAndPlay,
        Feature::TargetedQuit,
        Feature::TargetedEnd,
        Feature::StreamDvr,
        Feature::AwayWakeRelay,
        Feature::StreamDoctorV2,
        Feature::LaunchCurtain,
        Feature::AutoRateCheck,
        Feature::HubSync,
        Feature::PartyAudio,
        Feature::Gf16Fec,
        Feature::HiResPcm,
        Feature::AudioRedundancy,
        Feature::PakePairing,
        Feature::ChaChaCipher,
        Feature::AeadAudio,
        Feature::AckedLtr,
        Feature::InputRepeat,
        Feature::HdrCalibration,
        Feature::GamepadOverride,
        Feature::WorkstationWorkspaces,
        Feature::WorkstationControl,
        Feature::WorkstationDesktopInput,
        Feature::PairingGuide,
        Feature::WifiKeepAwake,
        Feature::PrivacyCurtain,
        Feature::MonitorSwitch,
        Feature::LaunchMonitor,
        Feature::FrameGeneration,
        Feature::DvrDownload,
        Feature::WorkstationAgent,
        Feature::GameUpdates,
        Feature::ScreenChange,
        Feature::GuestsChanged,
        Feature::HeadphoneSurround,
        Feature::GuestLaunch,
        Feature::VpnAddresses,
    ];
}

/// What would make an unsupported feature available.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// The host lacks something a newer version has. For a Rubylight host without the native
    /// API this is a 2.6.x host, and NVIDIA and Intel users cannot update to 3.0 (it is
    /// AMD-only), so the UI must not say "update the host" for it. Word it as "this host
    /// doesn't offer it".
    UpdateHost,
    Pair,
    ViewPermission,
    ClipboardPermission,
    CommandPermission,
    NoCommands,
    VirtualDisplayOff,
    VirtualDisplayDriver,
    HardwareMetricsOff,
    /// The host supports sleep but has not allowed it for this paired client.
    SleepPermission,
    /// The host supports restart/shutdown but has not granted it to this paired client.
    RestartShutdownPermission,
    /// The host offers pairing approval but has not granted it to this paired client.
    PairingApprovePermission,
    /// The host offers file transfer but has not allowed it for this device.
    FilePermission,
    /// The host forwards USB devices but has not allowed it for this device.
    UsbPermission,
    /// The host takes USB devices once somebody pressed Set up, its driver is installed, it
    /// restarted or its owner turned USB on again: [`Evidence::usb_state`] says which.
    UsbSetup,
    /// The host shares folders but has granted this device none.
    FolderPermission,
}

/// Whether a host offers a feature; an unsupported one may carry what would change that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Availability {
    Supported,
    /// `None`: nothing the user could change on the host alters it.
    Unsupported(Option<Reason>),
    Unknown,
}

impl Availability {
    pub(super) const NEVER: Availability = Availability::Unsupported(None);

    pub fn is_supported(self) -> bool {
        self == Availability::Supported
    }

    pub fn is_never(self) -> bool {
        self == Availability::NEVER
    }
}

/// ServerCodecModeSupport bits of the four PyroWave profiles.
pub const PYROWAVE_CODEC_BITS: u32 = 0x0080_0000 | 0x0100_0000 | 0x0200_0000 | 0x0400_0000;
/// Default bandwidth probe size; a host advertising another size gets no probe.
pub const PYROWAVE_BANDWIDTH_PROBE_BYTES: u32 = 32 * 1024 * 1024;

pub const PERMISSION_CONTROLLER: u32 = 1 << 8;
pub const PERMISSION_INPUT: u32 = 0x0000_1f00;
pub const PERMISSION_CLIPBOARD_SET: u32 = 1 << 16;
pub const PERMISSION_CLIPBOARD_READ: u32 = 1 << 17;
pub const PERMISSION_SERVER_COMMAND: u32 = 1 << 20;
pub const PERMISSION_LIST: u32 = 1 << 24;
pub const PERMISSION_VIEW: u32 = 1 << 25;
pub const PERMISSION_LAUNCH: u32 = 1 << 26;

/// Bitmask bits for [`Evidence::privacy_curtain_modes`].
pub const PRIVACY_CURTAIN_BLANK: u8 = 1;
pub const PRIVACY_CURTAIN_POSTER: u8 = 2;

/// The serverinfo fields capabilities are derived from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Evidence {
    pub game_stream: bool,
    pub sunshine_version: bool,
    pub paired: bool,
    pub rust_host_version: Option<String>,
    /// -1 when the host reports no permissions.
    pub permission: i64,
    pub server_commands: u32,
    pub virtual_display_capable: Option<bool>,
    pub virtual_display_default: Option<bool>,
    pub virtual_display_driver_ready: Option<bool>,
    pub virtual_display_hdr_capable: Option<bool>,
    pub frame_limiter: Option<bool>,
    pub pyrowave_fields: bool,
    pub pyrowave_probe_bytes: u32,
    pub pyrowave_codecs: u32,
    pub encoder_bitrate: bool,
    pub hardware_metrics_version: i32,
    pub network_path_version: i32,
    pub controller_preparation: bool,
    pub current_game_uuid: bool,
    /// Absent on older hosts. A paired host advertises "none" while idle.
    pub game_quit_target: Option<String>,
    /// What `currentgame` names is the PC's desktop (`GameIsDesktop`). False on older hosts.
    pub game_is_desktop: bool,
    pub cursor_shape_version: i32,
    /// `FrameWarpVersion`: listed only by hosts before 7.0.
    pub frame_warp_version: i32,
    /// `FrameWarpProtocol`: 2 for a host that runs Frame Warp 2.
    pub frame_warp_protocol: i32,
    /// `MotionCoverVersion`: 1 for a host that sends the picture's moves.
    pub motion_cover_version: i32,
    /// -1 when the host has no native API, 0 when it has one but not for this request (plain
    /// HTTP or an unpaired certificate), 1 or more for the highest version it serves.
    pub native_api_version: i32,
    /// -1 when serverinfo has no `PowerActionVersion`: hosts send it only to paired clients
    /// over HTTPS.
    pub power_action_version: i32,
    pub sleep_supported: bool,
    /// The host lets this paired client put it to sleep.
    pub sleep_allowed: bool,
    /// The native API's capabilities were read (see [`super::HostCapabilities::with_native`]); the
    /// fields below come from them, not from serverinfo.
    pub native_capabilities: bool,
    /// `files.upload` and `files.download` in the native features: on only while the host's
    /// file transfer setting is.
    pub files_upload: bool,
    pub files_download: bool,
    /// The device's `file_upload` and `file_download` permissions.
    pub file_upload_permission: bool,
    pub file_download_permission: bool,
    /// The 3.0 serverinfo fields, -1 when absent: `HdrFormats`, `AudioCodecs` and
    /// `AudioLayouts` are bit masks, the rest versions.
    pub hdr_formats: i32,
    pub fec_control_version: i32,
    pub bandwidth_probe_version: i32,
    pub audio_codecs: i32,
    pub audio_layouts: i32,
    pub text_input_version: i32,
    pub keyboard_layout_version: i32,
    pub pen_barrel_roll_version: i32,
    pub controller_identity_version: i32,
    pub pipeline_rates_version: i32,
    /// -1 without `DisplayScaleVersion`: the host ignores `rlDisplayScale`.
    pub display_scale_version: i32,
    /// `ScrollPointsPerNotch`: how far one wheel notch scrolls on the host's screen, in points;
    /// -1 where the host does not say (Windows, Linux and older hosts).
    pub scroll_points_per_notch: i32,
    /// -1 without `SecondScreenVersion`: the host ends the first stream when a second one of the
    /// device starts.
    pub second_screen_version: i32,
    /// -1 without `StreamDvrVersion`: the host keeps no clips.
    pub stream_dvr_version: i32,
    /// The image enhancements the host runs before encoding (`NvidiaEnhancements`,
    /// `rubylight_protocol::nvidia_enhance` bits); 0 for none.
    pub nvidia_enhancements: u8,
    /// `HdrDynamicControl`: the host honours `rlHdrDynamic` (`rubylight_protocol::hdr`).
    pub hdr_dynamic_control: bool,
    /// `RustHostLastFailure` is there, with a reason or empty: the host keeps why a stream failed.
    pub failure_reason: bool,
    /// -1 without `RustHostInternetPlayVersion` (paired serverinfo only), 0 when the host has
    /// Play over the internet off.
    pub internet_play_version: i32,
    /// -1 without `AwayWakeRelayVersion`: the host lets a paired device on its network wake it.
    pub away_wake_relay_version: i32,
    /// `usb`, `clipboard.image` and `folders` in the native features, and the device's `usb`
    /// and `shared_folders` permissions.
    pub usb_offered: bool,
    pub usb_permission: bool,
    /// Where the host stands with USB devices from this device; None from one that never takes
    /// any and from one before that tells, whose `usb` feature and permission decide alone.
    pub usb_state: Option<UsbHostState>,
    pub image_clipboard_offered: bool,
    pub folders_offered: bool,
    pub folder_permission: bool,
    /// `coop` in the native features.
    pub coop_offered: bool,
    /// The View streams permission from the native capabilities.
    pub view_permission: bool,
    /// `session.mic_only` in the native features, with the launch permission.
    pub mic_only_offered: bool,
    /// Native speakers-only mode with both View and Launch permission.
    pub speakers_only_offered: bool,
    pub continue_here_offered: bool,
    /// `power.restart`, `power.shutdown`, `power.hibernate` in native features, and their grants.
    pub restart_offered: bool,
    pub shutdown_offered: bool,
    pub hibernate_offered: bool,
    pub restart_shutdown_permission: bool,
    pub native_sleep_permission: bool,
    /// `update` in native features, with Host control.
    pub update_offered: bool,
    /// `pairing.approve` in native features, and `pairing_approve` or Host control grant.
    pub pairing_offered: bool,
    pub pairing_permission: bool,
    /// -1 without `QuickSuspendVersion`: the host does not pause games (or has it off).
    pub quick_suspend_version: i32,
    /// `session.quick_suspend` in native features, with Launch or Host control.
    pub quick_suspend_offered: bool,
    /// Both session features and the permission to launch games.
    pub pause_and_play_offered: bool,
    /// The native action requires Launch and Host control.
    pub targeted_quit_offered: bool,
    /// The scoped End action requires Launch.
    pub targeted_end_offered: bool,
    /// `stream.dvr` in native features.
    pub stream_dvr_offered: bool,
    /// `wake.relay` in native features, with the launch permission or Host control.
    pub wake_relay_offered: bool,
    /// `stream.doctor_v2` in native features, with View or Launch.
    pub stream_doctor_offered: bool,
    /// -1 without `LaunchCurtainVersion`: the host does not follow a game's start for a curtain.
    pub launch_curtain_version: i32,
    /// `session.launch_curtain` in native features.
    pub launch_curtain_offered: bool,
    /// Version in serverinfo, absent on older PCs.
    pub auto_rate_check_version: i32,
    /// Also available via Native v1.
    pub auto_rate_check_offered: bool,
    /// `audio.headphone_surround` in native features.
    pub headphone_surround_offered: bool,
    /// `hub.sync` in native features.
    pub hub_sync_offered: bool,
    /// -1 without `PartyAudioVersion`: the host does not offer Couch Party Audio.
    pub party_audio_version: i32,
    /// `audio.party` in native features.
    pub party_audio_offered: bool,
    /// `MaxVideoPacket`: the largest video packet this host accepts, including a client's
    /// 32-byte encryption header. 0 when the host offers no more than stock Moonlight's 1400.
    pub max_video_packet: u16,
    /// -1 without `FecGf16Version`: the host does not offer GF(2^16) video FEC.
    pub fec_gf16_version: i32,
    /// -1 without `AudioHiResPcmVersion`: the host does not offer Hi-Res PCM or audio redundancy.
    pub audio_hires_pcm_version: i32,
    /// `AudioHiResPcmMaxRate`: highest native Hi-Res PCM rate (> 48 kHz) offered by `/serverinfo`;
    /// `0` when absent (Windows, macOS, old hosts, or 48 kHz-only Linux).
    pub audio_hires_max_rate: u32,
    /// -1 without `PairingPakeVersion`: the host does not offer cert-bound SPAKE2 pairing.
    pub pairing_pake_version: i32,
    /// -1 without `SessionCiphers`: decimal bitmask (`1` AES-GCM, `2` ChaCha20, `4` AEAD audio/mic).
    pub session_ciphers: i32,
    /// -1 without `LtrAckVersion`: the host does not mark LTR frames for `0x0350` acks.
    pub ltr_ack_version: i32,
    /// -1 without `InputRepeatVersion`: the host does not take numbered input (`0x5554`).
    pub input_repeat_version: i32,
    /// -1 without `HdrCalibrationVersion`: the host does not accept `rlHdr*` calibration volume launch params.
    pub hdr_calibration_version: i32,
    /// -1 without `GamepadOverrideVersion`: the host does not accept the `rlGamepad` launch param.
    pub gamepad_override_version: i32,
    /// `workstation.workspaces.v1` in the current native capabilities listing. Only the
    /// listing enables it; gaming grant bits on their own never do.
    pub workstation_workspaces_offered: bool,
    /// `workstation.control.v1` in the current native capabilities listing. Only the
    /// listing enables it; gaming grant bits on their own never do.
    pub workstation_control_offered: bool,
    pub workstation_desktop_input_offered: bool,
    /// -1 without `PairingGuide`: the host offers no pre-pairing guidance copy. Only the exact
    /// version 1 is recognized; absent, malformed or newer values stay generic.
    pub pairing_guide_version: i32,
    /// -1 without `WifiKeepAwakeVersion`: the host does not offer opt-in Wi-Fi radio keep-awake.
    pub wifi_keepawake_version: i32,
    /// `session.privacy_curtain` or non-empty `privacy_curtain_modes` in native capabilities,
    /// with View or Launch.
    pub privacy_curtain_offered: bool,
    /// Supported active privacy curtain modes bitmask (`PRIVACY_CURTAIN_BLANK` /
    /// `PRIVACY_CURTAIN_POSTER`).
    pub privacy_curtain_modes: u8,
    /// `session.monitor_switch` in native features, with View or Launch.
    pub monitor_switch_offered: bool,
    /// `session.launch_monitor` in native features, with Launch.
    pub launch_monitor_offered: bool,
    /// `session.frame_generation` in native features, with View or Launch.
    pub frame_generation_offered: bool,
    /// `stream.dvr.download` in native features, with View or Launch.
    pub dvr_download_offered: bool,
    /// `workstation_agent` in native features, with View, Launch, or Host control.
    pub workstation_agent_offered: bool,
    /// `library.updates` in native features, with Launch.
    pub game_updates_offered: bool,
    /// -1 without `ScreenChangeVersion`: the host's virtual display keeps the size it started with.
    pub screen_change_version: i32,
    pub access_notice_version: i32,
    pub guests_changed_version: i32,
    pub guest_launch_version: i32,
    /// `VpnAddresses` element present in paired `/serverinfo`.
    pub vpn_addresses_offered: bool,
}
