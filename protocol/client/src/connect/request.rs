//! What a start asks of a host and what the host hands over for the session, whatever protocol
//! carries them.

use crate::http::{
    AppRole, DisplayLuminance, Feature, HostCapabilities, HostDisplay, LaunchWarning,
};
use crate::stream_settings::AudioConfiguration;
use rubylight_protocol::fec_report::FecChoice;
use rubylight_protocol::screen_change;

/// Starts an app, or rejoins the one that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchVerb {
    Launch,
    Resume,
}

impl LaunchVerb {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Resume => "resume",
        }
    }

    /// Reads [`Self::as_str`]; anything but a resume is a launch.
    pub fn from_name(name: &str) -> Self {
        if name == "resume" {
            Self::Resume
        } else {
            Self::Launch
        }
    }
}

/// Everything Nightjar sends to start or resume a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    pub app_id: i32,
    pub app_uuid: String,
    pub role: AppRole,
    /// Input-only by streaming the game at a small size (hosts without an input-only mode).
    pub small_stream_input_only: bool,
    /// An input-only session that carries only this device's microphone (`rlMicOnly=1`), for a
    /// host that lists [`Feature::MicOnly`].
    pub mic_only: bool,
    /// Listen to the host without launching an app or sending input.
    pub speakers_only: bool,
    pub width: u32,
    pub height: u32,
    /// The integer launch rate.
    pub fps: u32,
    /// An exact rate such as 5994 for 59.94 Hz, sent to hosts that read fractions; 0 for none.
    pub launch_refresh_rate_x100: u32,
    /// The display's rate x100; used as the fractional rate when it rounds to `fps`.
    pub client_refresh_rate_x100: u32,
    /// The "Host virtual display" setting.
    pub virtual_display: bool,
    /// The PC's render resolution, in percent of the stream resolution (`scaleFactor`): the
    /// virtual display is made this much larger or smaller and scaled to the stream size.
    pub virtual_display_scale: u32,
    /// The Windows scale (text and interface size) of the virtual display, in percent
    /// (`rlDisplayScale`); 0 keeps the PC's own. Sent only to hosts with
    /// [`Feature::DisplayScale`].
    pub virtual_display_dpi: u32,
    pub host_display: HostDisplay,
    /// The monitor of the PC this stream starts on (`rlLaunchMonitor`), by the ID the PC listed
    /// it under. Sent only to a host with [`Feature::LaunchMonitor`], by a stream with a picture
    /// that asks for no virtual display; `None` leaves the monitor to the PC.
    pub launch_monitor: Option<String>,
    pub vrr: bool,
    pub sops: bool,
    pub play_local_audio: bool,
    pub hdr: bool,
    /// The stream may negotiate a 10-bit format for SDR: with `hdr` off this sends `hdrMode=0`.
    /// The protocol has no flag for 10-bit SDR, and a host reads a 10-bit format without it as
    /// HDR, as stock clients mean it.
    pub ten_bit_sdr: bool,
    pub audio: AudioConfiguration,
    /// The remote input key and ID; the same values go into the stream configuration.
    pub ri_key: [u8; 16],
    pub ri_key_id: i32,
    /// Rubylight's prepared controller list (`rlControllers`), empty for none.
    pub prepared_controllers: String,
    pub gamepad_mask: u32,
    /// The slots in `gamepad_mask` that hold PlayStation controllers (`psmap`), so a host can
    /// prepare DualShock or DualSense pads for them; sent masked by `gamepad_mask`.
    pub playstation_mask: u32,
    pub persist_gamepads: bool,
    /// The video FEC to ask for (`rlFecPercentage`); `None`, and any host without
    /// `Feature::ClientFec`, keep the host's own.
    pub fec: Option<FecChoice>,
    /// Asks for mid-stream rate changes (`rlRateChange=1`, control message 0x553C). No host
    /// offers them before the launch, and every host ignores a parameter it does not know,
    /// so this goes to any host; the stream's DESCRIBE says whether it took it.
    pub rate_change: bool,
    /// The user confirmed closing the running app for this launch ([`CONFIRM_REPLACE`]).
    pub confirm_replace: bool,
    /// Present only on the explicit Pause and play action, from this PC's latest status.
    pub pause_and_play: Option<String>,
    /// Asks a Rubylight host to say when it restarts for a Windows session switch
    /// (`rlSessionSwitch=1`, [`rubylight_protocol::session_switch`]). Only a client that then
    /// reconnects by itself and can start the game again asks; the others hear an ordinary end.
    pub session_switch: bool,
    /// Asks a Rubylight host for clipboard sync (`rlClipboardSync=1`); it offers 0x5508 on
    /// DESCRIBE when the device's clipboard permissions allow it.
    pub clipboard_sync: bool,
    /// Asks a host that follows a game's start ([`Feature::LaunchCurtain`]) for its curtain
    /// state (`rlLaunchCurtain=1`, control message 0x5548), so the client can cover the PC's
    /// desktop and launchers until the game is in front. Only a stream with a picture asks.
    pub launch_curtain: bool,
    /// Asks a Rubylight host which Steam game the stream shows (`rlRunningGame=1`, control message
    /// 0x555D). Like a rate change, no host offers it before the launch.
    pub running_game: bool,
    /// Only a new, eligible Auto launch may use a check on this path.
    pub auto_rate: Option<nightjar_policy::rate_check::AutoRate>,
    /// Opts this stream into Couch Party Audio control sync (`rlPartyAudio=1`, `0x554C`) when
    /// the host advertises [`Feature::PartyAudio`].
    pub party_audio: bool,
    /// Asks a host that offers [`Feature::MotionCover`] for the picture's moves
    /// (`rlMotionCover=1`, control message 0x5559). Only a stream with a picture asks.
    pub motion_cover: bool,
    /// The start this stream's USB devices were brought under (`rlUsbStart`,
    /// [`rubylight_native_api::usb::UsbAttach::start`]); `None` when nothing comes along. Only a
    /// PC that takes devices before the launch gets one.
    pub usb_start: Option<String>,
    /// The PC's headphone surround for this stream (`audioHeadphoneSurround=on` or `off`), for a
    /// host with [`Feature::HeadphoneSurround`]; `None` leaves it to the PC
    /// (`nightjar_policy::spatial_sound`).
    pub headphone_surround: Option<bool>,
    /// A foldable's screen that is not in use now, in the stream's orientation: asks a host with
    /// [`Feature::ScreenChange`] to give its virtual display that size too
    /// (`rlScreenChange=1&rlOtherScreen=WxH`, control message 0x555E). `width` x `height` is the
    /// screen in use. Left out for sizes that are no pair ([`screen_change::fits`]) and for a
    /// launch that already rules out a display of exactly the stream's size.
    pub other_screen: Option<(u16, u16)>,
    /// The display's luminance, sent at launch to hosts other than Rubylight (which gets it in
    /// the DisplayCaps control message); `None` leaves it to the host.
    pub display_luminance: Option<DisplayLuminance>,
    /// Per-display HDR calibration volume (`rlHdrMinMillinits`, `rlHdrPeakNits`, `rlHdrMaxFallNits`),
    /// sent only when the host advertises [`Feature::HdrCalibration`].
    pub hdr_calibration: Option<rubylight_protocol::hdr_calibration::HdrCalibrationVolume>,
    /// RTX HDR for this stream (`rlRtxHdr`): `Some` turns it on or off over the app's choice,
    /// `None` follows the app. Sent only on HDR streams for an enhancement the host offers
    /// ([`HostCapabilities::nvidia_enhancements`]).
    pub rtx_hdr: Option<bool>,
    /// RTX Video enhancement for this stream (`rlRtxVideo`): `Some` turns it on or off over the
    /// app's choice, `None` follows the app. Sent only for an enhancement the host offers
    /// ([`HostCapabilities::nvidia_enhancements`]).
    pub rtx_video: Option<bool>,
    /// "HDR10 only": asks an HDR stream without HDR10+ and HDR Vivid (`rlHdrDynamic=0`). Sent
    /// only to hosts with [`HostCapabilities::hdr_dynamic_control`].
    pub hdr_static_only: bool,
    /// Per-game emulated controller override (`rlGamepad`), sent only to hosts advertising
    /// [`Feature::GamepadOverride`] and only when the value matches a canonical
    /// [`rubylight_protocol::gamepad_override::GAMEPAD_PROFILES`] token.
    pub gamepad: Option<String>,
    /// Opts into host-marked long-term reference frames (`rlLtrAck=1`, acknowledged via `0x0350`)
    /// when the host advertises [`Feature::AckedLtr`]. Only meaningful when the stream negotiates
    /// reference frame invalidation; disabling it avoids reserving extra LTR DPB slots on the host
    /// encoder when RFI is off.
    pub acked_ltr: bool,
}

impl Default for LaunchRequest {
    fn default() -> Self {
        Self {
            app_id: 0,
            app_uuid: String::new(),
            role: AppRole::Stream,
            small_stream_input_only: false,
            mic_only: false,
            speakers_only: false,
            width: 1920,
            height: 1080,
            fps: 60,
            launch_refresh_rate_x100: 0,
            client_refresh_rate_x100: 0,
            virtual_display: false,
            virtual_display_scale: 100,
            virtual_display_dpi: 0,
            host_display: HostDisplay::HostDefault,
            launch_monitor: None,
            vrr: false,
            sops: true,
            play_local_audio: false,
            hdr: false,
            ten_bit_sdr: false,
            audio: AudioConfiguration::STEREO,
            ri_key: [0; 16],
            ri_key_id: 0,
            prepared_controllers: String::new(),
            gamepad_mask: 0,
            playstation_mask: 0,
            persist_gamepads: false,
            fec: None,
            rate_change: false,
            confirm_replace: false,
            pause_and_play: None,
            session_switch: false,
            clipboard_sync: false,
            running_game: false,
            launch_curtain: false,
            auto_rate: None,
            party_audio: false,
            motion_cover: false,
            usb_start: None,
            headphone_surround: None,
            other_screen: None,
            display_luminance: None,
            hdr_calibration: None,
            rtx_hdr: None,
            rtx_video: None,
            hdr_static_only: false,
            gamepad: None,
            acked_ltr: true,
        }
    }
}

/// What a start asks one host for that the client has to act on itself once the stream runs. Each
/// is what the request wants, for a host that offers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchAsks {
    /// Clipboard sync (control message 0x5508).
    pub clipboard_sync: bool,
    /// The host's launch curtain (control message 0x5548).
    pub launch_curtain: bool,
    /// A foldable's other screen, which the host gives its display too (control message 0x555E).
    pub other_screen: Option<(u16, u16)>,
}

impl LaunchRequest {
    pub fn asks(&self, caps: &HostCapabilities) -> LaunchAsks {
        LaunchAsks {
            clipboard_sync: self.clipboard_sync
                && self.role != AppRole::RemoteMonitor
                && caps.supports_clipboard_sync_query(),
            launch_curtain: self.launch_curtain
                && self.role == AppRole::Stream
                && caps.has(Feature::LaunchCurtain),
            other_screen: self.screen_pair(caps),
        }
    }

    pub(crate) fn host_display_choice(&self, caps: &HostCapabilities) -> HostDisplay {
        if caps.has(Feature::HostDisplayModes) {
            self.host_display.for_role(self.role)
        } else {
            HostDisplay::HostDefault
        }
    }

    /// Whether this stream asks for a virtual display, whether or not the host has one.
    pub fn wants_virtual_display(&self, caps: &HostCapabilities) -> bool {
        self.role != AppRole::InputOnly
            && self
                .host_display_choice(caps)
                .requests_virtual_display(self.virtual_display)
    }

    /// The other screen's size, when this launch may name it to this host.
    fn screen_pair(&self, caps: &HostCapabilities) -> Option<(u16, u16)> {
        let other = self.other_screen?;
        let first = (
            u16::try_from(self.width).ok()?,
            u16::try_from(self.height).ok()?,
        );
        let scaled = self.virtual_display_scale != 100 && self.wants_virtual_display(caps);
        (self.role == AppRole::Stream
            && caps.has(Feature::ScreenChange)
            && self.host_display_choice(caps) != HostDisplay::Physical
            && !scaled
            && screen_change::fits(first, other))
        .then_some(other)
    }

    /// The monitor this launch names to this host.
    pub(crate) fn picked_monitor(&self, caps: &HostCapabilities) -> Option<&str> {
        self.launch_monitor.as_deref().filter(|id| {
            !id.is_empty()
                && self.role == AppRole::Stream
                && caps.has(Feature::LaunchMonitor)
                && !self.wants_virtual_display(caps)
        })
    }
}

/// A launch or resume the host accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launched {
    /// Identifies this run for a future Quit even if a different game has since taken over.
    pub game_target: Option<rubylight_native_api::session::GameTarget>,
    /// If true and the host did not issue a target, Quit is unavailable.
    pub targeted_quit: bool,
    /// The stream shows the PC's desktop (`GameIsDesktop`): there is no game to quit.
    pub desktop: bool,
    /// The HTTPS peer for this attempt. Resolving the name again can switch routes before RTSP.
    pub stream_address: Option<String>,
    /// What the session is started with.
    pub ticket: SessionTicket,
    /// A non-fatal setup fallback to show once the stream runs ([`LaunchWarning`]).
    pub warning: Option<LaunchWarning>,
}

/// What a host gave for the session it just started or rejoined, from the launch to the start of
/// the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionTicket {
    GameStream {
        /// `sessionUrl0`: the RTSP URL (rtsp:// or rtspenc://); missing on old GFE.
        rtsp_session_url: Option<String>,
    },
}

impl SessionTicket {
    /// The RTSP URL of a session over Moonlight's protocol, when the host gave one.
    pub fn rtsp_session_url(&self) -> Option<&str> {
        let Self::GameStream { rtsp_session_url } = self;
        rtsp_session_url.as_deref()
    }
}
