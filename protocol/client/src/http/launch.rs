//! The `/launch` and `/resume` query, with each extension only for a host that shows it
//! (NvHTTP.getLaunchQuery), and the reply.

use super::apps::AppRole;
use super::capabilities::{Feature, HostCapabilities};
use super::launch_warning::LaunchWarning;
use super::luminance::DisplayLuminance;
use super::transport::encode_query;
use super::{
    Error, LAUNCH_READ_TIMEOUT, LONG_CONNECT_TIMEOUT, Scheme, ServerInfo, der, launch_failure, xml,
};
use crate::sdp::AudioConfiguration;
use rubylight_protocol::clipboard_sync;
use rubylight_protocol::fec_report::{FecChoice, LAUNCH_PARAMETER};
use rubylight_protocol::{rate_change, screen_change};
use std::time::Duration;

pub use nightjar_policy::http::HostDisplay;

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

/// moonlight-common-c's LiGetLaunchUrlQueryParameters: video and control encryption (v0) and
/// encrypted RTSP (v1).
pub const CORE_LAUNCH_PARAMETERS: &str = "&corever=1";

/// Rubylight's launch parameter: 1 on the launch that answers a confirmed replace prompt, 0 on
/// every other, so a remembered launch or a retry never closes the running app by itself.
pub const CONFIRM_REPLACE: &str = "rlConfirmReplace";

/// The 410 a host that confirms replacement (Rubylight, Vibepollo) refuses a launch with while
/// another app runs; any other 410 is not a prompt.
const REPLACE_PROMPT: &str = "An app is already running. Launch this app again within 60 seconds to confirm that you want to close it.";
const TERMINATE_PROMPT: &str = "This will close the active stream but leave Remote Monitor and Remote Input connected. Launch Terminate again within 60 seconds to confirm this was intentional.";

/// Whether a refused launch asks the user to confirm closing the running app.
pub fn asks_to_confirm_replace(error: &Error) -> bool {
    matches!(error, Error::Status { code: 410, message } if message == REPLACE_PROMPT)
}

/// Whether a refused Terminate control-tile launch asks for confirmation.
pub fn asks_to_confirm_terminate(error: &Error) -> bool {
    matches!(error, Error::Status { code: 410, message } if message == TERMINATE_PROMPT)
}

fn reports_410(error: &Error, messages: &[&str]) -> bool {
    let Error::Status { code: 410, message } = error else {
        return false;
    };
    let trimmed = message.trim().strip_suffix('.').unwrap_or(message.trim());
    messages
        .iter()
        .any(|known| known.eq_ignore_ascii_case(trimmed))
}

/// Whether a 410 reply reports that a remote role control tile succeeded.
pub fn is_role_completed(role: AppRole, error: &Error) -> bool {
    match role {
        AppRole::RemoteMonitor => reports_410(
            error,
            &[
                "Remote monitor disconnected",
                "Remote Monitor disconnected successfully",
            ],
        ),
        AppRole::InputOnly => reports_410(
            error,
            &[
                "Remote input disconnected",
                "Remote Input disconnected successfully",
            ],
        ),
        AppRole::Stream => false,
    }
}

/// Whether a 410 reply reports that a Terminate control tile succeeded.
pub fn is_terminate_completed(error: &Error) -> bool {
    reports_410(
        error,
        &[
            "Application terminated",
            "Active stream terminated. Remote Monitor and Remote Input remain connected",
            "App terminated",
        ],
    )
}

/// Generates a random 16-byte remote input key.
pub fn random_ri_key() -> [u8; 16] {
    super::crypto::random::<16>()
}

impl super::HostClient {
    /// Starts an app. Waits up to [`LAUNCH_READ_TIMEOUT`] while the host prepares the session,
    /// then fails with [`super::LaunchUnanswered`]. None when the host declined without an error status.
    pub fn launch(
        &self,
        request: &LaunchRequest,
        server_info: &ServerInfo,
    ) -> Result<Option<Launched>, Error> {
        self.start("launch", request, server_info)
    }

    /// Rejoins the running app.
    pub fn resume(
        &self,
        request: &LaunchRequest,
        server_info: &ServerInfo,
    ) -> Result<Option<Launched>, Error> {
        self.start("resume", request, server_info)
    }

    fn start(
        &self,
        verb: &str,
        request: &LaunchRequest,
        server_info: &ServerInfo,
    ) -> Result<Option<Launched>, Error> {
        self.launch_with_timeout(verb, request, server_info, LAUNCH_READ_TIMEOUT)
    }

    pub fn launch_with_timeout(
        &self,
        verb: &str,
        request: &LaunchRequest,
        server_info: &ServerInfo,
        read_timeout: Duration,
    ) -> Result<Option<Launched>, Error> {
        self.launch_with_capabilities(
            verb,
            request,
            &server_info.capabilities,
            server_info.nvidia_server(),
            read_timeout,
        )
    }

    pub fn launch_with_capabilities(
        &self,
        verb: &str,
        request: &LaunchRequest,
        caps: &HostCapabilities,
        nvidia: bool,
        read_timeout: Duration,
    ) -> Result<Option<Launched>, Error> {
        if request.speakers_only
            && (!caps.has(Feature::SpeakersOnly)
                || request.mic_only
                || request.role != AppRole::InputOnly
                || request.small_stream_input_only
                || verb != "launch")
        {
            return Err(Error::InvalidArgument(
                "Speakers only needs a new, supported audio session".into(),
            ));
        }
        let route = request.route(verb, caps)?;
        let mut query = request.query(caps, nvidia);
        let plan = request.auto_rate.as_ref().filter(|_| {
            caps.has(Feature::AutoRateCheck)
                && verb == "launch"
                && !self.second_screen
                && request.role == AppRole::Stream
                && request.pause_and_play.is_none()
                && !request.mic_only
                && !request.speakers_only
                && !request.small_stream_input_only
        });
        let requested = self.take_auto_rate(plan, &mut query);
        if let Some(generation) = &request.pause_and_play {
            query.push_str("&rlPauseAndPlay=");
            query.push_str(generation);
        }
        // The bootstrap TCP peer is a single-use local bridge. Launch on
        // the authenticated tunnel so RTSP and media see that same peer.
        let _route = self.host.pin_route();
        let mut tunnel;
        let client = if let Some(peer) = self.host.launch_peer(self.http_port) {
            let info = self.server_info_https()?;
            let (_, reply) = self
                .internet_play(&info.capabilities)
                .map_err(|err| match err {
                    super::HostApiError::Host(cause) => cause,
                    _ => Error::Io(std::io::ErrorKind::NotConnected.into()),
                })?;
            let (http, https) =
                crate::internet::tailscale_stream(&info.unique_id, reply, &peer, || {
                    self.is_cancelled()
                })
                .map_err(|e| {
                    if self.is_cancelled() {
                        Error::Cancelled
                    } else {
                        Error::Io(std::io::Error::other(e))
                    }
                })?;
            tunnel = self.detached();
            tunnel.cancel = self.cancel.clone();
            tunnel.host = super::Host::parse(&http.ip().to_string())?;
            tunnel.http_port = http.port();
            tunnel.set_https_port(https);
            &tunnel
        } else {
            self
        };
        let started = std::time::Instant::now();
        let (body, peer) = client
            .request(
                Scheme::Https,
                route,
                Some(&query),
                LONG_CONNECT_TIMEOUT,
                Some(read_timeout),
                super::MAX_XML_RESPONSE_BYTES,
            )
            .map_err(|e| launch_failure(e, started.elapsed(), read_timeout))?;
        let raw = std::str::from_utf8(&body)
            .map_err(|_| Error::Malformed("host reply is not UTF-8".into()))?;
        let mut launched = parse_launch_for(raw, verb == "resume", caps.targeted_quit())?;
        if let Some(launch) = &mut launched {
            if requested && let (Some(peer), Some(plan)) = (peer, plan) {
                client.launch_check(peer, raw, plan);
            }
            launch.stream_address = peer.map(|peer| match peer {
                std::net::SocketAddr::V6(v6) if v6.scope_id() != 0 => {
                    format!("{}%{}", v6.ip(), v6.scope_id())
                }
                _ => peer.ip().to_string(),
            });
        }
        Ok(launched)
    }

    /// Disconnects a secondary role tile (`RemoteMonitor` or `InputOnly`) via `/launch`.
    pub fn disconnect_role(&self, role: AppRole) -> Result<bool, Error> {
        let app_id = match role {
            AppRole::RemoteMonitor => 2_147_483_502,
            AppRole::InputOnly => 2_147_483_503,
            AppRole::Stream => return Err(Error::InvalidArgument("Not a remote role".into())),
        };
        let query = format!(
            "appid={app_id}&rikey={}&rikeyid=0&localAudioPlayMode=0",
            der::hex_encode(&random_ri_key())
        );
        let parsed = self
            .request_text(
                super::Scheme::Https,
                "launch",
                Some(&query),
                super::LONG_CONNECT_TIMEOUT,
                Some(super::READ_TIMEOUT),
            )
            .and_then(|raw| {
                xml::parse_reply(&raw)?.required_text("gamesession")?;
                Ok(())
            });
        match parsed {
            Ok(()) => Ok(false),
            Err(err) if is_role_completed(role, &err) => Ok(true),
            Err(err) => Err(err),
        }
    }
}

impl LaunchRequest {
    // Older hosts ignore unknown launch parameters. The separate path ensures a
    // stale capability can never turn a pause into the ordinary replacement flow.
    fn route<'a>(&self, verb: &'a str, caps: &HostCapabilities) -> Result<&'a str, Error> {
        let Some(generation) = &self.pause_and_play else {
            return Ok(verb);
        };
        if verb != "launch"
            || self.confirm_replace
            || self.role != AppRole::Stream
            || self.app_id == 0
            || !caps.has(Feature::PauseAndPlay)
            || !rubylight_native_api::quick_suspend::valid_generation(generation)
        {
            return Err(Error::InvalidArgument(
                "The PC can no longer pause this game and start another one.".into(),
            ));
        }
        Ok("launch-paused")
    }

    fn host_display_choice(&self, caps: &HostCapabilities) -> HostDisplay {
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

    fn fractional_rate_x100(&self, caps: &HostCapabilities, launch_fps: u32) -> u32 {
        if !caps.has(Feature::FractionalRefresh) {
            return 0;
        }
        let explicit = self.launch_refresh_rate_x100;
        if (100..=100_000).contains(&explicit) {
            return explicit;
        }
        let display = self.client_refresh_rate_x100;
        if (100..=100_000).contains(&display) && (display + 50) / 100 == launch_fps {
            display
        } else {
            0
        }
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
    fn picked_monitor(&self, caps: &HostCapabilities) -> Option<&str> {
        self.launch_monitor.as_deref().filter(|id| {
            !id.is_empty()
                && self.role == AppRole::Stream
                && caps.has(Feature::LaunchMonitor)
                && !self.wants_virtual_display(caps)
        })
    }

    /// The query for `/launch` or `/resume`, including [`CORE_LAUNCH_PARAMETERS`].
    /// `nvidia` is GameStream (ServerInfo::nvidia_server).
    pub fn query(&self, caps: &HostCapabilities, nvidia: bool) -> String {
        let input_only = self.role == AppRole::InputOnly;
        let gamepads = if self.role == AppRole::RemoteMonitor {
            0
        } else {
            self.gamepad_mask
        };
        // GFE falls back to 720p60 for SOPS when asked for more than 60 FPS.
        let fps = if nvidia && self.fps > 60 { 0 } else { self.fps };
        // Sunshine reads the rate as an integer and would truncate 59.94 to 59.
        let fractional = self.fractional_rate_x100(caps, fps);
        let rate = if fractional > 0 {
            format!("{}.{:02}", fractional / 100, fractional % 100)
        } else {
            fps.to_string()
        };
        let host_display = self.host_display_choice(caps);
        let virtual_display = caps.has(Feature::VirtualDisplay) && self.wants_virtual_display(caps);
        let vrr = if input_only || !self.vrr || !caps.has(Feature::HostVrr) {
            ""
        } else if caps.uses_legacy_vrr_query() {
            // Older hosts read only vrr; newer hosts read clientVrrRequested.
            "&clientVrrRequested=1&vrr=1"
        } else {
            "&clientVrrRequested=1"
        };
        let mut sops = self.sops;
        if nvidia {
            // GFE forces SOPS to 720p60 for resolutions other than 720p, 1080p and 4K.
            let pixels = self.width as u64 * self.height as u64;
            if pixels > 1280 * 720 && pixels != 1920 * 1080 && pixels != 3840 * 2160 {
                sops = false;
            }
        }

        let mut q = format!("appid={}", self.app_id);
        if !self.app_uuid.is_empty() {
            q.push_str(&format!("&appuuid={}", encode_query(&self.app_uuid)));
        }
        if self.role == AppRole::RemoteMonitor {
            q.push_str("&remote_monitor=1");
        } else if input_only && !self.small_stream_input_only {
            q.push_str("&input_only=1");
            if self.mic_only {
                q.push_str("&rlMicOnly=1");
            } else if self.speakers_only {
                q.push_str("&rlSpeakersOnly=1");
            }
        }
        q.push_str(&format!("&mode={}x{}x{rate}", self.width, self.height));
        if virtual_display {
            q.push_str(&format!(
                "&virtualDisplay=1&scaleFactor={}",
                self.virtual_display_scale
            ));
        }
        // Also without virtualDisplay=1: the host makes a virtual display of its own by default
        // and ignores the scale for a stream on a physical one.
        if !input_only && self.virtual_display_dpi != 0 && caps.has(Feature::DisplayScale) {
            q.push_str(&format!("&rlDisplayScale={}", self.virtual_display_dpi));
        }
        if let Some(value) = host_display.wire_value() {
            q.push_str(&format!("&hostDisplay={value}"));
        }
        q.push_str(vrr);
        q.push_str(&format!("&additionalStates=1&sops={}", u8::from(sops)));
        q.push_str(&format!(
            "&rikey={}&rikeyid={}",
            der::hex_encode(&self.ri_key),
            self.ri_key_id
        ));
        if self.hdr && !input_only {
            q.push_str("&hdrMode=1&clientHdrCapVersion=0&clientHdrCapSupportedFlagsInUint32=0&clientHdrCapMetaDataId=NV_STATIC_METADATA_TYPE_1&clientHdrCapDisplayData=0x0x0x0x0x0x0x0x0x0x0");
        } else if self.ten_bit_sdr && !input_only {
            q.push_str("&hdrMode=0");
        }
        q.push_str(&format!(
            "&localAudioPlayMode={}",
            u8::from(self.play_local_audio)
        ));
        q.push_str(&format!(
            "&surroundAudioInfo={}",
            self.audio.surround_audio_info()
        ));
        if !self.prepared_controllers.is_empty() {
            q.push_str(&format!("&rlControllers={}", self.prepared_controllers));
        }
        q.push_str(&format!(
            "&remoteControllersBitmap={gamepads}&gcmap={gamepads}"
        ));
        // Additive: hosts that do not read it ignore it.
        let playstation = self.playstation_mask & gamepads & 0xFFFF;
        q.push_str(&format!("&psmap={playstation}"));
        let persist = self.role != AppRole::RemoteMonitor && self.persist_gamepads;
        q.push_str(&format!("&gcpersist={}", u8::from(persist)));
        // The display's luminance as Moonlight V+ sends it to Sunshine-family hosts; hosts that
        // accept DisplayCaps in-stream receive it over the control stream once streaming starts.
        if let Some(luminance) = self
            .display_luminance
            .filter(|_| !input_only && !caps.receives_display_caps_in_stream())
        {
            q.push_str(&luminance.query_parameters());
        }
        if caps.supports_confirm_replace_query() {
            q.push_str(&format!(
                "&{CONFIRM_REPLACE}={}",
                u8::from(self.confirm_replace)
            ));
        }
        if self.session_switch && self.role == AppRole::Stream && caps.takes_session_switch_query()
        {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::session_switch::LAUNCH_PARAMETER
            ));
        }
        if let Some(fec) = self.fec.filter(|_| caps.has(Feature::ClientFec)) {
            q.push_str(&format!("&{LAUNCH_PARAMETER}={}", fec.as_param()));
        }
        if self.clipboard_sync
            && self.role != AppRole::RemoteMonitor
            && caps.supports_clipboard_sync_query()
        {
            q.push_str(&format!("&{}=1", clipboard_sync::LAUNCH_PARAMETER));
        }
        if self.rate_change {
            q.push_str(&format!("&{}=1", rate_change::LAUNCH_PARAMETER));
        }
        if self.running_game && self.role == AppRole::Stream {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::running_game::LAUNCH_PARAMETER
            ));
        }
        if self.launch_curtain && self.role == AppRole::Stream && caps.has(Feature::LaunchCurtain) {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::launch_curtain::LAUNCH_PARAMETER
            ));
        }
        if self.party_audio && self.role == AppRole::Stream && caps.party_audio_control() {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::party_audio::LAUNCH_PARAMETER
            ));
        }
        if self.motion_cover && self.role == AppRole::Stream && caps.has(Feature::MotionCover) {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::motion_cover::LAUNCH_PARAMETER
            ));
        }
        if let Some(start) = &self.usb_start {
            q.push_str(&format!(
                "&{}={}",
                rubylight_native_api::usb::START_OPTION,
                encode_query(start)
            ));
        }
        if let Some(on) = self
            .headphone_surround
            .filter(|_| self.role == AppRole::Stream && caps.has(Feature::HeadphoneSurround))
        {
            q.push_str(&format!(
                "&audioHeadphoneSurround={}",
                if on { "on" } else { "off" }
            ));
        }
        if let Some(other) = self.screen_pair(caps) {
            q.push_str(&format!(
                "&{}=1&{}={}",
                screen_change::LAUNCH_PARAMETER,
                screen_change::OTHER_PARAMETER,
                screen_change::format_size(other)
            ));
        }
        if self.role == AppRole::Stream && self.acked_ltr && caps.has(Feature::AckedLtr) {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::session_cipher::LTR_ACK_LAUNCH_PARAMETER
            ));
        }
        if self.role == AppRole::Stream && caps.takes_access_notice_query() {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::access::LAUNCH_PARAMETER
            ));
        }
        if self.role == AppRole::Stream && caps.has(Feature::GuestsChanged) {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::guests_changed::LAUNCH_PARAMETER
            ));
        }
        if self.role != AppRole::RemoteMonitor && caps.has(Feature::InputRepeat) {
            q.push_str(&format!(
                "&{}=1",
                rubylight_protocol::input_repeat::LAUNCH_PARAMETER
            ));
        }
        if !input_only {
            for (name, value) in rubylight_protocol::nvidia_enhance::launch_parameters(
                caps.nvidia_enhancements(),
                self.rtx_hdr.filter(|_| self.hdr),
                self.rtx_video,
            ) {
                q.push_str(&format!("&{name}={value}"));
            }
        }
        if self.hdr_static_only && self.hdr && !input_only && caps.hdr_dynamic_control() {
            q.push_str(&format!(
                "&{}=0",
                rubylight_protocol::hdr::DYNAMIC_LAUNCH_PARAMETER
            ));
        }
        if let Some(calibrated) = self
            .hdr_calibration
            .filter(|_| self.hdr && !input_only && caps.has(Feature::HdrCalibration))
        {
            for (name, value) in calibrated.launch_parameters() {
                q.push_str(&format!("&{name}={value}"));
            }
        }
        if self.role != AppRole::RemoteMonitor
            && caps.has(Feature::GamepadOverride)
            && let Some(profile) =
                rubylight_protocol::gamepad_override::parse_gamepad_choice(self.gamepad.as_deref())
        {
            q.push_str(&format!(
                "&{}={profile}",
                rubylight_protocol::gamepad_override::GAMEPAD_PARAMETER
            ));
        }
        if let Some(id) = self.picked_monitor(caps) {
            q.push_str(&format!(
                "&{}={}",
                rubylight_native_api::launch_monitor::LAUNCH_OPTION,
                encode_query(id)
            ));
        }
        q.push_str(CORE_LAUNCH_PARAMETERS);
        q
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
    /// The PC takes only controllers from this stream (`ControllersOnly`, a co-op player's).
    /// False on hosts that don't say it.
    pub controllers_only: bool,
    /// The HTTPS peer for this attempt. Resolving the name again can switch routes before RTSP.
    pub stream_address: Option<String>,
    /// `sessionUrl0`: the RTSP URL (rtsp:// or rtspenc://); missing on old GFE.
    pub rtsp_session_url: Option<String>,
    /// A non-fatal setup fallback to show once the stream runs ([`LaunchWarning`]).
    pub warning: Option<LaunchWarning>,
}

/// The reason the host names for refusing, if this client knows it.
fn refused(text: &str, error: Error) -> Error {
    use rubylight_protocol::session_switch::{OTHER_ACCOUNT, REFUSAL};
    let named = || xml::parse(text).ok()?.find_text(REFUSAL);
    match error {
        Error::Status { code, message } if named().as_deref() == Some(OTHER_ACCOUNT) => {
            Error::OtherAccount { code, message }
        }
        other => other,
    }
}

/// Reads a launch (`resume` false) or resume reply; None when the host answered 0.
pub fn parse_launch_reply(text: &str, resume: bool) -> Result<Option<Launched>, Error> {
    parse_launch_for(text, resume, false)
}

fn parse_launch_for(
    text: &str,
    resume: bool,
    targeted_quit: bool,
) -> Result<Option<Launched>, Error> {
    let root = xml::parse_reply(text).map_err(|error| refused(text, error))?;
    let field = if resume { "resume" } else { "gamesession" };
    if root.required_text(field)? == "0" {
        return Ok(None);
    }
    // A separate game needs its launch ID even after RTSP ends. A bare
    // "separate" (non-game role) never authorizes an unscoped /cancel.
    Ok(Some(Launched {
        game_target: root
            .find_text("GameQuitTarget")
            .filter(|_| targeted_quit)
            .and_then(|value| rubylight_native_api::session::GameTarget::parse(&value)),
        targeted_quit,
        desktop: root.find_text("GameIsDesktop").as_deref() == Some("1"),
        controllers_only: root.find_text("ControllersOnly").as_deref() == Some("1"),
        stream_address: None,
        rtsp_session_url: root.find_text("sessionUrl0"),
        warning: super::launch_warning::parse(text, &root),
    }))
}

#[cfg(test)]
mod tests;
