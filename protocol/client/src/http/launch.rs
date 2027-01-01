//! The `/launch` and `/resume` query, with each extension only for a host that shows it
//! (NvHTTP.getLaunchQuery), and the reply.

use super::apps::AppRole;
use super::capabilities::{Feature, HostCapabilities};
use super::transport::encode_query;
use super::{
    Error, HostStatus, InternetPlay, LAUNCH_READ_TIMEOUT, LONG_CONNECT_TIMEOUT, Scheme, ServerInfo,
    der, launch_failure, xml,
};
use crate::session::HostInfo;
use crate::stream_settings::SCM_H264;
use rubylight_protocol::clipboard_sync;
use rubylight_protocol::fec_report::LAUNCH_PARAMETER;
use rubylight_protocol::{rate_change, screen_change};
use std::time::Duration;

pub use crate::connect::request::{LaunchRequest, LaunchVerb, Launched, SessionTicket};
pub use nightjar_policy::http::HostDisplay;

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

impl SessionTicket {
    /// What the session needs to know about the host that gave this ticket. `address` is where it
    /// answered, `codec_mode_support` the trusted `SCM_*` formats to negotiate with; a host that
    /// names none encodes H.264.
    pub fn host_info(
        self,
        address: String,
        status: &HostStatus,
        codec_mode_support: u32,
    ) -> HostInfo {
        let Self::GameStream { rtsp_session_url } = self;
        HostInfo {
            address,
            app_version: status
                .game_stream()
                .app_version
                .clone()
                .unwrap_or_else(|| "7.1.431.-1".into()),
            rtsp_session_url,
            server_codec_mode_support: if codec_mode_support != 0 {
                codec_mode_support
            } else {
                SCM_H264
            },
        }
    }
}

impl super::HostClient {
    /// Starts an app. Waits up to [`LAUNCH_READ_TIMEOUT`] while the host prepares the session,
    /// then fails with [`super::LaunchUnanswered`]. None when the host declined without an error status.
    pub fn launch(
        &self,
        request: &LaunchRequest,
        server_info: &ServerInfo,
    ) -> Result<Option<Launched>, Error> {
        self.start(LaunchVerb::Launch, request, server_info)
    }

    /// Rejoins the running app.
    pub fn resume(
        &self,
        request: &LaunchRequest,
        server_info: &ServerInfo,
    ) -> Result<Option<Launched>, Error> {
        self.start(LaunchVerb::Resume, request, server_info)
    }

    fn start(
        &self,
        verb: LaunchVerb,
        request: &LaunchRequest,
        server_info: &ServerInfo,
    ) -> Result<Option<Launched>, Error> {
        self.launch_with_timeout(verb, request, server_info, LAUNCH_READ_TIMEOUT)
    }

    pub fn launch_with_timeout(
        &self,
        verb: LaunchVerb,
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
        verb: LaunchVerb,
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
                || verb != LaunchVerb::Launch)
        {
            return Err(Error::InvalidArgument(
                "Speakers only needs a new, supported audio session".into(),
            ));
        }
        let route = request.route(verb, caps)?;
        let mut query = request.query(caps, nvidia);
        let plan = request.auto_rate.as_ref().filter(|_| {
            caps.has(Feature::AutoRateCheck)
                && verb == LaunchVerb::Launch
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
        let tunnel;
        let client = if let Some(peer) = self.host.launch_peer(self.http_port) {
            tunnel = self.over_tailscale(|host_id, reply| {
                crate::internet::tailscale_stream(host_id, reply, &peer, || self.is_cancelled())
            })?;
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
        let mut launched = parse_launch_for(raw, verb == LaunchVerb::Resume, caps.targeted_quit())?;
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

    /// This host over the tunnel that `reach` opens with the host's internet play details: a client
    /// whose launch, RTSP and media all see the same peer.
    fn over_tailscale(
        &self,
        reach: impl FnOnce(&str, InternetPlay) -> Result<(std::net::SocketAddr, u16), String>,
    ) -> Result<super::HostClient, Error> {
        let info = self.server_info_https()?;
        let (_, reply) = self
            .internet_play(&info.capabilities)
            .map_err(|err| match err {
                super::HostApiError::Host(cause) => cause,
                _ => Error::Io(std::io::ErrorKind::NotConnected.into()),
            })?;
        let (http, https) = reach(&info.unique_id, reply).map_err(|e| {
            if self.is_cancelled() {
                Error::Cancelled
            } else {
                Error::Io(std::io::Error::other(e))
            }
        })?;
        let mut tunnel = self.detached();
        tunnel.cancel = self.cancel.clone();
        tunnel.host = super::Host::parse(&http.ip().to_string())?;
        tunnel.http_port = http.port();
        tunnel.set_https_port(https);
        Ok(tunnel)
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
    fn route(&self, verb: LaunchVerb, caps: &HostCapabilities) -> Result<&'static str, Error> {
        let Some(generation) = &self.pause_and_play else {
            return Ok(verb.as_str());
        };
        if verb != LaunchVerb::Launch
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
        let asks = self.asks(caps);
        if asks.clipboard_sync {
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
        if asks.launch_curtain {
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
        if let Some(other) = asks.other_screen {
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
        stream_address: None,
        ticket: SessionTicket::GameStream {
            rtsp_session_url: root.find_text("sessionUrl0"),
        },
        warning: super::launch_warning::parse(text, &root),
    }))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_tests;
