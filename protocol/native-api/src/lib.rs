//! Wire types of the Rubylight native API v1.
//!
//! The host serves them under [`PREFIX`] and Nightjar's `nightjar-core` reads
//! them, with shared consent checks and local setup helpers. The contract is
//! `docs/native-api.md`.
//!
//! Changes within v1 are additive: response types ignore unknown fields,
//! enums decode values they don't know as `Unknown`, and request types reject
//! unknown fields so typos fail loudly.
pub mod advice;
pub mod audio;
pub mod auto_rate_check;
pub mod capabilities;
pub mod coop;
pub mod curtain;
pub mod doctor;
pub mod dvr;
pub mod error;
pub mod files;
pub mod folders;
pub mod frame_generation;
pub mod guests;
pub mod hub;
pub mod launch_monitor;
pub mod library;
pub mod mcp_ipc;
pub mod monitor_switch;
pub mod pairing;
pub mod party_audio;
pub mod power;
pub mod privacy_curtain;
pub mod quick_suspend;
pub mod radeon;
pub mod session;
pub mod usb;
pub mod wake;
pub mod wake_relay;
pub mod workspace;
pub mod workstation;
pub mod workstation_agent;
pub mod workstation_refusals;
pub mod workstation_workspaces;

/// The version this crate describes. It is also the `NativeApiVersion` value
/// a paired client sees in `/serverinfo`.
pub const API_VERSION: u32 = 1;
/// Path prefix of every endpoint.
pub const PREFIX: &str = "/api/native/v1";
/// The `/serverinfo` XML element that announces the API.
pub const SERVERINFO_FIELD: &str = "NativeApiVersion";

/// Feature strings in `Capabilities::features`. Clients ignore unknown ones.
pub mod feature {
    pub const LIBRARY: &str = "library";
    /// [`crate::library::Game::update`] is filled in where a store's files say it, and
    /// `POST /library/update` asks the store to update a game without starting a stream.
    pub const LIBRARY_UPDATES: &str = "library.updates";
    pub const SESSION: &str = "session";
    pub const CLOSE_GAME: &str = "session.close_game";
    pub const RADEON_READ: &str = "radeon.read";
    pub const RADEON_WRITE: &str = "radeon.write";
    /// `Session::launcher` is filled in.
    pub const SESSION_LAUNCHER: &str = "session.launcher";
    /// `Session::launch_step` is filled in while a launch waits.
    pub const SESSION_LAUNCH_STEP: &str = "session.launch_step";
    /// `Session::radeon_profile` is filled in, and apps carry a Radeon profile.
    pub const RADEON_PROFILE: &str = "radeon.profile";
    /// `POST /session/couch-menu` opens and closes the menu the host draws into
    /// the stream (since 1.1.0).
    pub const COUCH_MENU: &str = "session.couch_menu";
    /// `POST /session/continue-here` moves the running game's stream to the caller, and the
    /// session carries `playing_on` and `moved_to`.
    pub const CONTINUE_HERE: &str = "session.continue_here";
    /// `GET` and `POST /session/switch-user` show Windows' own sign-in screen so another
    /// Windows account can sign in, one person at a time.
    pub const SWITCH_USER: &str = "session.switch_user";
    /// `GET /wake` lists the PC's wake targets.
    pub const WAKE: &str = "wake";
    /// `GET /audio` and its writes carry `audio.night_mode`, and launches take
    /// `audioNightMode`.
    pub const AUDIO_NIGHT_MODE: &str = "audio.night_mode";
    /// `GET /audio` and its writes carry `audio.headphone_surround`, and
    /// launches take `audioHeadphoneSurround`.
    pub const AUDIO_HEADPHONE_SURROUND: &str = "audio.headphone_surround";
    /// Launches take `input_only=1&rlMicOnly=1`: a session that only plays
    /// the device's microphone on the host, without picture, sound or input.
    /// It needs the launch permission, but not the host's input-only mode.
    pub const MIC_ONLY: &str = "session.mic_only";
    /// Audio playback without a picture, input or microphone. Requires View and Launch.
    pub const SPEAKERS_ONLY: &str = "session.speakers_only";
    /// `POST /files` answers: the host's File transfer setting is on.
    pub const FILES_UPLOAD: &str = "files.upload";
    /// `GET /files` and `GET /files/content` answer, as above.
    pub const FILES_DOWNLOAD: &str = "files.download";
    /// USB forwarding: the `0x553A` control channel and [`crate::usb::TUNNEL_PATH`]
    /// answer, while USB devices are on at the host and its USB/IP driver is
    /// ready. [`crate::usb::SETUP_PATH`] gets there and answers without it.
    pub const USB: &str = "usb";
    /// `GET` and `POST /actions/clipboard?type=png` carry images, while the host's
    /// `clipboard_image` setting is on.
    pub const CLIPBOARD_IMAGE: &str = "clipboard.image";
    /// The [`crate::folders`] routes browse and transfer the device's shared
    /// folders, while the host shares at least one.
    pub const FOLDERS: &str = "folders";
    /// `/folders/{id}/dav/` mounts a shared folder over WebDAV (class 1).
    /// Defined for 3.0; not yet served.
    pub const FOLDERS_MOUNT: &str = "folders.mount";
    /// [`crate::coop`]: `GET /coop` and `POST /coop/join` answer, while the
    /// host can run Nucleus Co-op sessions.
    pub const COOP: &str = "coop";
    /// [`crate::power`]: `GET /power` and `POST /power/restart` answer.
    pub const POWER_RESTART: &str = "power.restart";
    /// `GET /power` and `POST /power/shutdown` answer.
    pub const POWER_SHUTDOWN: &str = "power.shutdown";
    /// `GET /power` and `POST /power/hibernate` answer, while full hibernation
    /// (S4 with a full hibernation file) is enabled on this PC.
    pub const POWER_HIBERNATE: &str = "power.hibernate";
    /// `GET /update` and `POST /update/install` answer: the host installs
    /// its own updates.
    pub const UPDATE: &str = "update";
    /// [`crate::pairing`]: a device with Host control lists, approves and
    /// denies pairing requests, while the host's pairing setting is on.
    pub const PAIRING_APPROVE: &str = "pairing.approve";
    /// [`crate::guests`]: `GET /session/guests` and its actions answer, while the host's
    /// `guest_join` lets another device join the running game as a guest.
    pub const SESSION_GUESTS: &str = "session.guests";
    /// [`crate::guests::InviteCreate`]: `GET /session/guests/invites` and its actions answer,
    /// while pairing new devices is on: invites to play over the internet.
    pub const GUEST_INVITES: &str = "session.guest-invites";
    /// [`crate::quick_suspend`]: `GET /session/suspend`, `POST /session/suspend` and
    /// `POST /session/resume`, while Quick Suspend is on in the host's settings.
    pub const QUICK_SUSPEND: &str = "session.quick_suspend";
    /// A guarded launch can keep one previous game paused until the new game ends.
    pub const PAUSE_AND_PLAY: &str = "session.pause_and_play";
    /// Paired clients with Launch and Host control can POST a GameTarget to /session/quit-game.
    pub const TARGETED_QUIT: &str = "session.targeted_quit";
    /// Paired clients with Launch may restore their PC for a named foreground game.
    pub const TARGETED_END: &str = "session.targeted_end";
    /// [`crate::dvr`]: `GET /dvr`, `POST /dvr/clip`, `POST /dvr/record`, `GET /dvr/clips` and
    /// `DELETE /dvr/clips/{id}` answer: the host keeps instant-replay clips. Whether the
    /// replay buffer runs for this stream is in `GET /dvr`.
    pub const STREAM_DVR: &str = "stream.dvr";
    /// [`crate::wake_relay`]: `GET /wake/relay` and `POST /wake/relay/enroll` answer, while the
    /// host's `away_wake_relay` (with Play over the internet) is on: a paired device on the PC's
    /// network wakes it for a device that is away.
    pub const WAKE_RELAY: &str = "wake.relay";
    /// [`crate::doctor`]: `GET /stream/doctor` reads which host stage lost the caller's stream
    /// time, and `POST /stream/doctor/apply` applies or undoes a session-only remedy.
    pub const STREAM_DOCTOR_V2: &str = "stream.doctor_v2";
    /// [`crate::curtain`]: `GET /session/curtain` and `POST /session/curtain/dismiss` answer,
    /// while the host follows a game's start for a launch curtain (`launch_curtain`).
    pub const LAUNCH_CURTAIN: &str = "session.launch_curtain";
    /// A paired client may check its stream budget before launching.
    pub const AUTO_RATE_CHECK: &str = "session.auto_rate_check";
    /// [`crate::workstation_workspaces`] is available to an attached Work controller.
    pub const WORKSTATION_WORKSPACES: &str = "workstation.workspaces.v1";
    /// [`crate::workstation`]: the seven `/workstation/*` routes answer, only
    /// while a verified Work provider is registered and the caller holds a
    /// live Work grant (view or control) on its access path.
    pub const WORKSTATION_CONTROL: &str = "workstation.control.v1";
    /// Explicit device permission and feedback for Windows desktop input.
    pub const WORKSTATION_DESKTOP_INPUT: &str = "workstation.desktop_input.v1";
    /// [`crate::hub`]: `GET /hub/snapshot`, `PUT`/`DELETE /hub/profiles/{id}`, and
    /// `GET /hub/covers/{app_id}` sync covers, stream profiles, and override visibility.
    pub const HUB_SYNC: &str = "hub.sync";
    /// [`crate::party_audio`]: `GET` and `POST /audio/party` read and adjust per-device Couch
    /// Party Audio mix, voice ducking, per-slot pan/mute, and host speaker mirroring.
    pub const AUDIO_PARTY: &str = "audio.party";
    /// [`crate::privacy_curtain`]: `GET` and `POST /session/privacy-curtain` read and toggle
    /// the host's physical monitor privacy curtain (`off` / `blank` / `poster`).
    pub const PRIVACY_CURTAIN: &str = "session.privacy_curtain";
    /// [`crate::frame_generation`]: `GET` and `POST /session/frame-generation` read and switch
    /// the frames Lossless Scaling generates for the caller's game. Only where it is installed.
    pub const FRAME_GENERATION: &str = "session.frame_generation";
    /// [`crate::monitor_switch`]: `GET /session/displays` lists active displays for live
    /// mid-stream monitor switching and `POST /session/displays/switch` moves the caller's
    /// eligible stream to a chosen display.
    pub const MONITOR_SWITCH: &str = "session.monitor_switch";
    /// [`crate::launch_monitor`]: `GET /session/launch-monitors` lists the monitors a launch can
    /// name with `rlLaunchMonitor`, so that its stream starts on the one chosen.
    pub const LAUNCH_MONITOR: &str = "session.launch_monitor";
    /// [`crate::dvr`]: `GET /dvr/clips/{id}/content` streams a saved MP4 clip with RFC-9110
    /// byte-range support (`Accept-Ranges: bytes`, `200`/`206`/`416`).
    pub const DVR_DOWNLOAD: &str = "stream.dvr.download";
    /// [`crate::workstation_agent`]: `GET` and `POST /workstation/agent` expose the host AI
    /// agent safety HUD and remote human-supervision controls (`approve`, `deny`, `pause`,
    /// `takeover`, `reset`).
    pub const WORKSTATION_AGENT: &str = "workstation_agent";
}
