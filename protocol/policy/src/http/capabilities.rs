//! What one host can do, judged only from its serverinfo reply. Port of Nightjar's
//! HostCapabilities.java: the family names the host for labels and protocol quirks; features
//! alone decide what a client offers.

mod availability;
mod parse;
mod types;

pub use parse::parse_rubylight_version;
pub(crate) use parse::video_packet_offer;
pub use types::*;

use super::native_types::NativeCapabilities;

/// A host's capabilities. [`HostCapabilities::UNKNOWN`] is a host never reached.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HostCapabilities {
    evidence: Option<Evidence>,
}

const HOST_DISPLAY_MODES_VERSION: [u32; 4] = [2, 2, 1, u32::MAX];

/// `HostCapabilities.NATIVE_PEN_BARREL_ROLL`: the `native_features` bit (16) for a host
/// that accepts pen barrel-roll input.
pub const NATIVE_PEN_BARREL_ROLL: u32 = 16;
/// `HostCapabilities.NATIVE_FAILURE_REASON`: the host keeps why a stream failed
/// ([`HostCapabilities::keeps_failure_reason`]). 32 is Java's own motion cover bit.
pub const NATIVE_FAILURE_REASON: u32 = 64;

impl Evidence {
    fn family(&self) -> Family {
        if self.game_stream {
            Family::GameStream
        } else if self.rust_host_version.is_some() {
            Family::Rubylight
        } else if self.pyrowave_fields || self.frame_limiter.is_some() {
            Family::Vibepollo
        } else if self.permission != -1
            || self.server_commands > 0
            || self.virtual_display_capable.is_some()
        {
            Family::Apollo
        } else if self.sunshine_version {
            Family::Sunshine
        } else {
            Family::Unknown
        }
    }

    fn has_permission(&self, mask: u32) -> bool {
        self.permission == -1 || (self.permission as u32 & mask) != 0
    }

    pub(super) fn can_view(&self) -> bool {
        self.has_permission(PERMISSION_VIEW | PERMISSION_LAUNCH)
    }

    /// Rubylight, or the extension fields that Vibepollo added and Rubylight also sends.
    pub(super) fn vibepollo_extensions(&self) -> bool {
        self.rust_host_version.is_some() || self.frame_limiter.is_some()
    }

    /// No evidence: an unrecognized host rules nothing out; Apollo and Vibepollo hide some
    /// fields from unpaired clients.
    pub(super) fn absent(&self, hidden_until_paired: bool) -> Availability {
        let family = self.family();
        if family == Family::Unknown
            || (hidden_until_paired
                && !self.paired
                && matches!(family, Family::Apollo | Family::Vibepollo))
        {
            Availability::Unknown
        } else {
            Availability::NEVER
        }
    }

    pub(super) fn rubylight_version(&self) -> Option<[u32; 4]> {
        self.rust_host_version
            .as_deref()
            .and_then(parse_rubylight_version)
    }

    pub(super) fn virtual_display(&self) -> Availability {
        match self.virtual_display_capable {
            None => self.absent(true),
            Some(false) if self.rust_host_version.is_some() => {
                Availability::Unsupported(Some(Reason::VirtualDisplayOff))
            }
            Some(false) => Availability::NEVER,
            Some(true) if self.virtual_display_driver_ready == Some(false) => {
                Availability::Unsupported(Some(Reason::VirtualDisplayDriver))
            }
            Some(true) => Availability::Supported,
        }
    }
}

impl HostCapabilities {
    pub fn from_server_info_xml(xml: &str) -> Result<Self, super::Error> {
        Ok(Self::from_evidence(Evidence::parse_xml(xml)?))
    }

    /// A host never reached from this device: nothing is known, so nothing is ruled out.
    pub const UNKNOWN: HostCapabilities = HostCapabilities { evidence: None };

    pub fn from_evidence(evidence: Evidence) -> Self {
        Self {
            evidence: Some(evidence),
        }
    }

    pub fn evidence(&self) -> Option<&Evidence> {
        self.evidence.as_ref()
    }

    /// Where the host stands with USB devices from this device, once its native capabilities
    /// said so ([`Self::with_native`]).
    pub fn usb_state(&self) -> Option<rubylight_native_api::usb::UsbHostState> {
        self.evidence()?.usb_state
    }

    /// These capabilities with what the native API's `GET /capabilities` adds: the file
    /// transfer, USB, image clipboard, shared folder and co-op features and permissions. Read it
    /// again after every serverinfo refresh; until then those features are unknown. A host
    /// never reached stays unknown.
    pub fn with_native(&self, native: &NativeCapabilities) -> Self {
        let Some(mut evidence) = self.evidence.clone() else {
            return Self::UNKNOWN;
        };
        let features = &native.capabilities.features;
        let listed = |name: &str| features.iter().any(|f| f == name);
        evidence.native_capabilities = true;
        evidence.files_upload = listed("files.upload");
        evidence.files_download = listed("files.download");
        evidence.file_upload_permission = native.files.file_upload;
        evidence.file_download_permission = native.files.file_download;
        evidence.usb_offered = listed("usb");
        evidence.usb_permission = native.files.usb;
        evidence.usb_state = native.capabilities.usb.as_ref().map(|usb| usb.state);
        evidence.image_clipboard_offered = listed("clipboard.image");
        evidence.folders_offered = listed("folders");
        evidence.folder_permission = native.files.shared_folders;
        evidence.coop_offered = listed("coop");
        evidence.view_permission = native.capabilities.permissions.view;
        evidence.speakers_only_offered = listed("session.speakers_only")
            && evidence.view_permission
            && native.capabilities.permissions.launch;
        // Starting one takes the launch permission, so it is offered only with that.
        evidence.mic_only_offered =
            listed("session.mic_only") && native.capabilities.permissions.launch;
        // The host refuses a press without View and Launch.
        let permissions = &native.capabilities.permissions;
        evidence.continue_here_offered =
            listed("session.continue_here") && permissions.view && permissions.launch;
        evidence.restart_offered = listed("power.restart");
        evidence.shutdown_offered = listed("power.shutdown");
        evidence.hibernate_offered = listed("power.hibernate");
        evidence.restart_shutdown_permission = native.files.restart_shutdown;
        evidence.native_sleep_permission = native.files.sleep;
        evidence.update_offered = listed("update") && permissions.host_control;
        evidence.pairing_offered = listed("pairing.approve");
        evidence.pairing_permission = native.files.pairing_approve || permissions.host_control;
        // Pausing or resuming takes Launch or Host control.
        evidence.quick_suspend_offered = listed(rubylight_native_api::feature::QUICK_SUSPEND)
            && (permissions.launch || permissions.host_control);
        evidence.pause_and_play_offered = permissions.launch
            && evidence.quick_suspend_offered
            && listed(rubylight_native_api::feature::PAUSE_AND_PLAY);
        evidence.targeted_end_offered =
            permissions.launch && listed(rubylight_native_api::feature::TARGETED_END);
        evidence.targeted_quit_offered = permissions.launch
            && permissions.host_control
            && listed(rubylight_native_api::feature::TARGETED_QUIT);
        evidence.stream_dvr_offered = listed(rubylight_native_api::feature::STREAM_DVR);
        evidence.wake_relay_offered =
            listed("wake.relay") && (permissions.launch || permissions.host_control);
        // Reading it takes View or Launch; a remedy takes Launch, which the host checks.
        evidence.stream_doctor_offered = listed(rubylight_native_api::feature::STREAM_DOCTOR_V2)
            && (permissions.view || permissions.launch);
        evidence.launch_curtain_offered = listed(rubylight_native_api::feature::LAUNCH_CURTAIN);
        evidence.auto_rate_check_offered = listed(rubylight_native_api::feature::AUTO_RATE_CHECK);
        evidence.hub_sync_offered = listed(rubylight_native_api::feature::HUB_SYNC);
        evidence.party_audio_offered = listed(rubylight_native_api::feature::AUDIO_PARTY);
        evidence.headphone_surround_offered =
            listed(rubylight_native_api::feature::AUDIO_HEADPHONE_SURROUND);
        evidence.workstation_workspaces_offered = native.capabilities.api_version == 1
            && listed(rubylight_native_api::feature::WORKSTATION_WORKSPACES);
        evidence.workstation_control_offered = native.capabilities.api_version == 1
            && listed(rubylight_native_api::feature::WORKSTATION_CONTROL);
        evidence.privacy_curtain_offered = listed(rubylight_native_api::feature::PRIVACY_CURTAIN)
            && (permissions.view || permissions.launch);
        evidence.monitor_switch_offered = listed(rubylight_native_api::feature::MONITOR_SWITCH)
            && (permissions.view || permissions.launch);
        // Naming a monitor also takes Keyboard, which the host checks before it lists this.
        evidence.launch_monitor_offered =
            listed(rubylight_native_api::feature::LAUNCH_MONITOR) && permissions.launch;
        // Changing it takes Launch and Host control, which the host checks and says.
        evidence.frame_generation_offered = listed(rubylight_native_api::feature::FRAME_GENERATION)
            && (permissions.view || permissions.launch);
        evidence.dvr_download_offered = listed(rubylight_native_api::feature::DVR_DOWNLOAD)
            && (permissions.view || permissions.launch);
        evidence.workstation_agent_offered =
            listed(rubylight_native_api::feature::WORKSTATION_AGENT)
                && (permissions.view || permissions.launch || permissions.host_control);
        evidence.game_updates_offered =
            listed(rubylight_native_api::feature::LIBRARY_UPDATES) && permissions.launch;
        Self::from_evidence(evidence)
    }

    /// Once the paired PC advertises targeted Quit, never issue a legacy
    /// cancel, even if its other response is missing the game identity.
    pub fn targeted_quit(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|e| e.paired && (e.game_quit_target.is_some() || e.targeted_quit_offered))
    }

    /// Home can confirm only the foreground game. A device's separate game
    /// must be identified by the reply that started its stream.
    pub fn quit_target(&self) -> Option<rubylight_native_api::session::GameTarget> {
        let e = self.evidence.as_ref().filter(|e| e.paired)?;
        rubylight_native_api::session::GameTarget::parse(e.game_quit_target.as_deref()?)
            .filter(|target| !target.separate)
    }

    /// Whether what this device sees running on the PC is its desktop, which has no game to quit.
    pub fn runs_desktop(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|e| e.paired && e.game_is_desktop)
    }

    /// Capture the game shown on Home before the request can wait in a queue.
    /// A missing target on a supporting host is never an unscoped Quit.
    pub fn confirmed_quit(
        &self,
        app_id: u32,
    ) -> Result<Option<rubylight_native_api::session::GameTarget>, super::Error> {
        if !self.targeted_quit() {
            return Ok(None);
        }
        self.quit_target()
            .filter(|target| target.app_id == app_id)
            .map(Some)
            .ok_or_else(|| super::Error::Status {
                code: 409,
                message: "The running game changed.".into(),
            })
    }

    pub fn native_api_version(&self) -> i32 {
        self.evidence.as_ref().map_or(-1, |e| e.native_api_version)
    }

    /// Play over the internet as the PC last said it to this paired device: 0 while it is off
    /// there, -1 without it, None for a PC nothing is known of.
    pub fn internet_play_version(&self) -> Option<i32> {
        self.evidence.as_ref().map(|e| e.internet_play_version)
    }

    pub fn hdr_formats(&self) -> i32 {
        if self.has(Feature::DolbyVision) || self.has(Feature::Hlg) {
            self.evidence.as_ref().map_or(0, |e| {
                e.hdr_formats
                    & i32::from(rubylight_protocol::hdr::ALL | rubylight_protocol::hdr::OFFER_FLAGS)
            })
        } else {
            0
        }
    }

    pub fn native_features(&self) -> u32 {
        (u32::from(self.has(Feature::PyroWaveRecords)))
            | (u32::from(self.has(Feature::ControllerIdentity)) << 1)
            | (u32::from(self.cursor_shape_large()) << 2)
            | (u32::from(self.cursor_state()) << 3)
            | (if self.has(Feature::PenBarrelRoll) {
                NATIVE_PEN_BARREL_ROLL
            } else {
                0
            })
            | (if self.keeps_failure_reason() {
                NATIVE_FAILURE_REASON
            } else {
                0
            })
    }

    /// Whether the host keeps why this device's latest stream failed (`RustHostLastFailure`), so
    /// that an empty answer also says something: nothing went wrong there.
    pub fn keeps_failure_reason(&self) -> bool {
        self.evidence.as_ref().is_some_and(|e| e.failure_reason)
    }

    /// The host's `CursorShapeVersion` is 2: it accepts a cursor request edge above 96 and may
    /// send version 2 images that carry the original extent of a shrunk cursor.
    pub fn cursor_shape_large(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|evidence| evidence.cursor_shape_version >= 2)
    }

    /// The host's `CursorShapeVersion` is 3: it sends cursor state (visibility, the clip rect,
    /// whether the cursor is in the video) to a request that asks, which automatic mouse mode
    /// switches on.
    pub fn cursor_state(&self) -> bool {
        self.evidence.as_ref().is_some_and(|evidence| {
            evidence.cursor_shape_version
                >= i32::from(rubylight_protocol::cursor_shape::STATE_SERVERINFO_VERSION)
        })
    }

    pub fn offers_enhancement(&self, bit: u8) -> bool {
        (self.nvidia_enhancements() & bit) != 0
    }

    pub fn enhancement_parameters(&self, rtx_hdr: Option<bool>, rtx_video: Option<bool>) -> String {
        let mut out = String::new();
        for (k, v) in rubylight_protocol::nvidia_enhance::launch_parameters(
            self.nvidia_enhancements(),
            rtx_hdr,
            rtx_video,
        ) {
            out.push('&');
            out.push_str(k);
            out.push('=');
            out.push_str(v);
        }
        out
    }

    pub fn family(&self) -> Family {
        self.evidence
            .as_ref()
            .map_or(Family::Unknown, Evidence::family)
    }

    /// The Rubylight version the host reports, or None for other hosts.
    pub fn host_version(&self) -> Option<&str> {
        self.evidence.as_ref()?.rust_host_version.as_deref()
    }

    pub fn availability(&self, feature: Feature) -> Availability {
        self.evidence
            .as_ref()
            .map_or(Availability::Unknown, |e| e.availability(feature))
    }

    pub fn has(&self, feature: Feature) -> bool {
        self.availability(feature).is_supported()
    }

    /// Whether the host grants at least one bit in `mask` (or reports no permissions at all).
    pub fn has_permission(&self, mask: u32) -> bool {
        self.evidence
            .as_ref()
            .is_none_or(|e| e.has_permission(mask))
    }

    /// The image enhancements the host offers to turn on or off per stream
    /// (`rubylight_protocol::nvidia_enhance` bits), 0 for a host without any.
    pub fn nvidia_enhancements(&self) -> u8 {
        self.evidence.as_ref().map_or(0, |e| e.nvidia_enhancements)
    }

    /// Whether the host takes `rlHdrDynamic` to leave HDR10+ and HDR Vivid out of a stream.
    pub fn hdr_dynamic_control(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|e| e.hdr_dynamic_control)
    }

    /// Whether the host's `/serverinfo` advertises `PartyAudioVersion == 1` and accepts
    /// `rlPartyAudio=1` at launch so `DESCRIBE` can offer `0x554C` even before `/capabilities`
    /// has been merged. Full UI/Native API availability still requires `Feature::PartyAudio`.
    pub fn party_audio_control(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|e| e.party_audio_version == 1)
    }

    /// `MaxVideoPacket`: the largest video packet this host accepts, including a client's 32-byte
    /// encryption header. 0 when it offers no more than stock Moonlight's 1400 bytes; a stream's
    /// DESCRIBE offer may be smaller still.
    pub fn max_video_packet(&self) -> u16 {
        self.evidence.as_ref().map_or(0, |e| e.max_video_packet)
    }

    /// Legacy Rubylight evidence matching `Evidence::family()`'s precedence (`MJOLNIR` GameStream
    /// evidence wins over a stray `RustHostVersion` tag).
    fn is_legacy_rubylight_evidence(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|e| !e.game_stream && e.rust_host_version.is_some())
    }

    /// Whether the host takes a one-byte index for `0x5501` server commands (Rubylight)
    /// rather than Apollo's four-byte little-endian payload.
    pub fn one_byte_server_commands(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// The PC has explicitly offered a working virtual display as this device's default.
    pub fn virtual_display_default(&self) -> bool {
        self.has(Feature::VirtualDisplay)
            && self
                .evidence
                .as_ref()
                .is_some_and(|e| e.virtual_display_default == Some(true))
    }

    /// Whether the host reads the `clientWireless` RTSP route hint.
    pub fn supports_client_wireless_hint(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// Whether the host may expose Foundation Sunshine's `/api/abr` controller at stream start
    /// (never probed on hosts with Rubylight's own bitrate controller or `Feature::RuntimeBitrate`).
    pub fn may_probe_foundation_abr(&self) -> bool {
        !self.is_legacy_rubylight_evidence() && !self.has(Feature::RuntimeBitrate)
    }

    /// Whether older versions of this host still read `&vrr=1` beside `&clientVrrRequested=1`.
    pub fn uses_legacy_vrr_query(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// Whether the host receives display luminance via the in-stream `DisplayCaps` control message
    /// rather than Moonlight V+ `/launch` query parameters.
    pub fn receives_display_caps_in_stream(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// Whether the host accepts the `&confirm_replace=` launch parameter.
    pub fn supports_confirm_replace_query(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// Whether the host accepts the `&clipboard_sync=1` launch parameter and reports when it
    /// declines to offer clipboard sync on `DESCRIBE`.
    pub fn supports_clipboard_sync_query(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// Only ask for a paired-device notice this engine understands.
    pub fn takes_access_notice_query(&self) -> bool {
        self.evidence().is_some_and(|e| {
            e.access_notice_version == i32::from(rubylight_protocol::access::SERVERINFO_VERSION)
        })
    }

    /// Whether to ask the host to say when it restarts for a Windows session switch
    /// (`rlSessionSwitch=1`, `rubylight_protocol::session_switch`): a Rubylight host.
    pub fn takes_session_switch_query(&self) -> bool {
        self.is_legacy_rubylight_evidence()
    }

    /// Supported or not known yet: for behavior that does no harm on a host without it.
    pub fn may_have(&self, feature: Feature) -> bool {
        !matches!(self.availability(feature), Availability::Unsupported(_))
    }

    pub fn supported(&self) -> Vec<Feature> {
        Feature::ALL.into_iter().filter(|&f| self.has(f)).collect()
    }

    /// The codec support to negotiate with: PyroWave bits count only from a host that shows
    /// PyroWave.
    pub fn trusted_codec_mode_support(&self, server_codec_mode_support: u32) -> u32 {
        if self.has(Feature::PyroWave) {
            server_codec_mode_support
        } else {
            server_codec_mode_support & !PYROWAVE_CODEC_BITS
        }
    }
}

#[cfg(test)]
#[path = "capabilities_tests.rs"]
mod tests;
