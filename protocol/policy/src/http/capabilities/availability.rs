//! Feature availability matrix computed from parsed host [`Evidence`].

use super::HOST_DISPLAY_MODES_VERSION;
use super::types::{
    Availability, Evidence, Family, Feature, PERMISSION_CLIPBOARD_READ, PERMISSION_CLIPBOARD_SET,
    PERMISSION_SERVER_COMMAND, PYROWAVE_BANDWIDTH_PROBE_BYTES, Reason,
};
use rubylight_native_api::usb::UsbHostState;

impl Evidence {
    pub(super) fn availability(&self, feature: Feature) -> Availability {
        use Availability::{Supported, Unknown, Unsupported};
        let rubylight = self.rust_host_version.is_some();
        let update = Unsupported(Some(Reason::UpdateHost));
        let pair = Unsupported(Some(Reason::Pair));
        match feature {
            Feature::Permissions => {
                if self.permission != -1 {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::OtpPairing => {
                if self.permission != -1 || rubylight {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::Clipboard => {
                if self.permission == -1 {
                    self.absent(false)
                } else if !self.paired {
                    pair
                } else if self.can_view()
                    && self.permission as u32
                        & (PERMISSION_CLIPBOARD_READ | PERMISSION_CLIPBOARD_SET)
                        != 0
                {
                    Supported
                } else {
                    Unsupported(Some(Reason::ClipboardPermission))
                }
            }
            Feature::ServerCommands => {
                if self.permission == -1 {
                    if self.server_commands > 0 {
                        Supported
                    } else {
                        self.absent(false)
                    }
                } else if !self.paired {
                    pair
                } else if self.permission as u32 & PERMISSION_SERVER_COMMAND == 0 {
                    Unsupported(Some(Reason::CommandPermission))
                } else if self.server_commands > 0 {
                    Supported
                } else {
                    Unsupported(Some(Reason::NoCommands))
                }
            }
            Feature::AppUuids => {
                if self.current_game_uuid {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            // Rubylight and Vibepollo look an appuuid up before the ID.
            Feature::LaunchByUuid => {
                if self.vibepollo_extensions() {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::VirtualDisplay => self.virtual_display(),
            Feature::VirtualDisplayHdr => {
                let display = self.virtual_display();
                if !display.is_supported() {
                    display
                } else {
                    match self.virtual_display_hdr_capable {
                        None => self.absent(false),
                        Some(true) => Supported,
                        Some(false) => Availability::NEVER,
                    }
                }
            }
            Feature::HostDisplayModes => {
                if !rubylight {
                    self.absent(false)
                } else if !self
                    .rubylight_version()
                    .is_some_and(|v| v >= HOST_DISPLAY_MODES_VERSION)
                {
                    update
                } else {
                    self.virtual_display()
                }
            }
            Feature::DisplayScale => {
                if !rubylight {
                    self.absent(false)
                } else if self.display_scale_version < 1 {
                    update
                } else {
                    self.virtual_display()
                }
            }
            // Rubylight, Apollo and Vibepollo read "59.94"; Sunshine truncates it to 59.
            Feature::FractionalRefresh => {
                if self.vibepollo_extensions() || self.permission != -1 {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::HostTiming => {
                if rubylight {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            // VRR applies only to a virtual display (the host warns when it is
            // requested on a physical stream), so `HostVrr` is supported only
            // with a supported virtual display, unlike the session features
            // in the arm below.
            Feature::HostVrr => {
                if self.vibepollo_extensions() && self.virtual_display().is_supported() {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::RemoteSessionTiles | Feature::HostConfirmsReplacement => {
                if self.vibepollo_extensions() {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::RuntimeBitrate => {
                let missing = if rubylight {
                    !self.encoder_bitrate
                } else {
                    self.frame_limiter.is_none()
                };
                if missing {
                    if rubylight {
                        update
                    } else {
                        self.absent(false)
                    }
                } else if !self.paired {
                    pair
                } else if self.can_view() {
                    Supported
                } else {
                    Unsupported(Some(Reason::ViewPermission))
                }
            }
            Feature::PyroWave => {
                if !self.pyrowave_fields && !rubylight {
                    self.absent(true)
                } else if self.pyrowave_codecs != 0 {
                    Supported
                } else {
                    Availability::NEVER
                }
            }
            Feature::PyroWaveRecords => {
                let pyrowave = self.availability(Feature::PyroWave);
                if !pyrowave.is_supported() {
                    pyrowave
                } else if !rubylight || self.rubylight_version().is_some_and(|v| v[0] >= 2) {
                    // Rubylight frames records since 2.0.0-rc.1; Vibepollo since it offered PyroWave.
                    Supported
                } else {
                    Availability::NEVER
                }
            }
            Feature::PyroWaveBandwidthProbe => {
                if !self.pyrowave_fields {
                    if rubylight { update } else { self.absent(true) }
                } else if !self.paired {
                    pair
                } else if self.pyrowave_probe_bytes == PYROWAVE_BANDWIDTH_PROBE_BYTES {
                    Supported
                } else {
                    Availability::NEVER
                }
            }
            Feature::HardwareMetrics => {
                if self.hardware_metrics_version == -1 {
                    if rubylight {
                        update
                    } else {
                        self.absent(false)
                    }
                } else if !self.paired {
                    pair
                } else if !self.can_view() {
                    Unsupported(Some(Reason::ViewPermission))
                } else if self.hardware_metrics_version == 1 {
                    Supported
                } else {
                    Unsupported(Some(Reason::HardwareMetricsOff))
                }
            }
            Feature::NetworkPath => {
                if self.network_path_version == -1 {
                    if rubylight {
                        update
                    } else {
                        self.absent(false)
                    }
                } else if !self.paired {
                    pair
                } else if self.network_path_version == 1 {
                    Supported
                } else {
                    Unsupported(Some(Reason::ViewPermission))
                }
            }
            Feature::FrameLimiterStatus => {
                if self.frame_limiter == Some(true) {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::ControllerPreparation => {
                if self.controller_preparation {
                    Supported
                } else if rubylight {
                    update
                } else {
                    self.absent(false)
                }
            }
            Feature::WebUi => {
                if self.game_stream {
                    Availability::NEVER
                } else if self.family() != Family::Unknown {
                    Supported
                } else {
                    Unknown
                }
            }
            Feature::CursorShape => {
                if self.cursor_shape_version >= 1 {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            Feature::AutomaticMouse => {
                if self.cursor_shape_version
                    >= i32::from(rubylight_protocol::cursor_shape::STATE_SERVERINFO_VERSION)
                {
                    Supported
                } else {
                    self.absent(false)
                }
            }
            // A host before 7.0 lists only `FrameWarpVersion`: its Frame Warp took the eight-byte
            // request this client no longer sends, so the player is told to update the PC.
            Feature::FrameWarp => {
                if self.frame_warp_protocol >= 2 {
                    Supported
                } else if self.frame_warp_version >= 1 {
                    update
                } else {
                    self.absent(false)
                }
            }
            Feature::MotionCover => self.serverinfo_version(self.motion_cover_version),
            // The host reports 0 over plain HTTP and to an unpaired certificate.
            Feature::NativeApi => {
                if self.native_api_version == -1 {
                    if rubylight {
                        update
                    } else {
                        self.absent(false)
                    }
                } else if !self.paired || self.native_api_version < 1 {
                    pair
                } else {
                    Supported
                }
            }
            // Rubylight and Vibepollo send the power fields only to a paired HTTPS client.
            Feature::Sleep => {
                if self.power_action_version == -1 {
                    // A paired HTTPS serverinfo always carries the power fields when the
                    // host has them, so their absence there rules Sleep out.
                    if !rubylight {
                        if self.paired {
                            Availability::NEVER
                        } else {
                            self.absent(true)
                        }
                    } else if !self.paired {
                        pair
                    } else {
                        update
                    }
                } else if !self.paired {
                    pair
                } else if self.power_action_version < 1 || !self.sleep_supported {
                    Availability::NEVER
                } else if !self.sleep_allowed {
                    Unsupported(Some(Reason::SleepPermission))
                } else {
                    Supported
                }
            }
            // From the native capabilities: the host's features, then the device's permission.
            Feature::FileUpload | Feature::FileDownload => {
                let (offered, allowed) = if feature == Feature::FileUpload {
                    (self.files_upload, self.file_upload_permission)
                } else {
                    (self.files_download, self.file_download_permission)
                };
                let native = self.availability(Feature::NativeApi);
                if !native.is_supported() {
                    native
                } else if !self.native_capabilities {
                    Unknown
                } else if !offered {
                    Availability::NEVER
                } else if !allowed {
                    Unsupported(Some(Reason::FilePermission))
                } else {
                    Supported
                }
            }
            // A 3.0 host leaves a field out when a setting or its hardware rules the feature
            // out, so a missing field says "not offered", never "update the host".
            Feature::DolbyVision => {
                self.serverinfo_bits(self.hdr_formats, rubylight_protocol::hdr::DOLBY_VISION)
            }
            Feature::Hlg => self.serverinfo_bits(self.hdr_formats, rubylight_protocol::hdr::HLG),
            Feature::ClientFec => self.serverinfo_version(self.fec_control_version),
            Feature::BandwidthProbe => self.serverinfo_version(self.bandwidth_probe_version),
            Feature::AudioPassthrough => {
                use rubylight_protocol::audio_ext::{CODEC_AC3, CODEC_EAC3, CODEC_PCM};
                // Without the field, a Sunshine-family host may still offer Dolby in its
                // DESCRIBE (`a=x-ss-audio-codec-offer`), which only the stream's handshake sees.
                if self.audio_codecs < 0
                    && matches!(
                        self.family(),
                        Family::Sunshine | Family::Apollo | Family::Vibepollo
                    )
                {
                    Unknown
                } else {
                    self.serverinfo_bits(self.audio_codecs, CODEC_PCM | CODEC_AC3 | CODEC_EAC3)
                }
            }
            Feature::Surround714 => self.serverinfo_bits(
                self.audio_layouts,
                rubylight_protocol::audio_ext::LAYOUT_MASK_714,
            ),
            Feature::TextInput => self.serverinfo_version(self.text_input_version),
            Feature::ClientKeyboardLayout => self.serverinfo_version(self.keyboard_layout_version),
            Feature::PenBarrelRoll => self.serverinfo_version(self.pen_barrel_roll_version),
            Feature::ControllerIdentity => {
                self.serverinfo_version(self.controller_identity_version)
            }
            Feature::PipelineRates => self.serverinfo_version(self.pipeline_rates_version),
            Feature::SecondScreen => self.serverinfo_version(self.second_screen_version),
            Feature::InternetPlay => self.serverinfo_version(self.internet_play_version),
            // The host lists the feature only once it works, and says itself what is missing.
            Feature::UsbForwarding => match self.usb_state {
                Some(
                    UsbHostState::NeedsSetup
                    | UsbHostState::SettingUp
                    | UsbHostState::NeedsRestart
                    | UsbHostState::NeedsAdministrator
                    | UsbHostState::Off,
                ) => self.native_feature(true, Some(Reason::UsbSetup)),
                Some(UsbHostState::NotAllowed) => {
                    self.native_feature(true, Some(Reason::UsbPermission))
                }
                // Ready, a state from a newer host, or a host that tells none.
                Some(UsbHostState::Ready | UsbHostState::Unknown) | None => {
                    let refused = (!self.usb_permission).then_some(Reason::UsbPermission);
                    self.native_feature(self.usb_offered, refused)
                }
            },
            Feature::ImageClipboard => {
                let native = self.native_feature(self.image_clipboard_offered, None);
                if native.is_supported() {
                    self.availability(Feature::Clipboard)
                } else {
                    native
                }
            }
            Feature::SharedFolders => {
                let refused = (!self.folder_permission).then_some(Reason::FolderPermission);
                self.native_feature(self.folders_offered, refused)
            }
            // No permission reason: a device without Join co-op still sees the sessions and
            // returns to its own slot; each session says why it cannot take a free one.
            Feature::Coop => self.native_feature(self.coop_offered, None),
            Feature::MicOnly => self.native_feature(self.mic_only_offered, None),
            Feature::SpeakersOnly => self.native_feature(self.speakers_only_offered, None),
            Feature::ContinueHere => self.native_feature(self.continue_here_offered, None),
            Feature::PcRestart => self.native_feature(
                self.restart_offered,
                (!self.restart_shutdown_permission).then_some(Reason::RestartShutdownPermission),
            ),
            Feature::PcShutdown => self.native_feature(
                self.shutdown_offered,
                (!self.restart_shutdown_permission).then_some(Reason::RestartShutdownPermission),
            ),
            Feature::PcHibernate => self.native_feature(
                self.hibernate_offered,
                (!self.native_sleep_permission).then_some(Reason::SleepPermission),
            ),
            Feature::HostUpdate => self.native_feature(self.update_offered, None),
            Feature::PairingApprove => self.native_feature(
                self.pairing_offered,
                (!self.pairing_permission).then_some(Reason::PairingApprovePermission),
            ),
            // Serverinfo first: a host with the setting off lists neither, and says so before
            // its native capabilities are read.
            Feature::QuickSuspend | Feature::PauseAndPlay => {
                let version = self.serverinfo_version_known(
                    self.quick_suspend_version,
                    i32::from(rubylight_protocol::quick_suspend::SERVERINFO_VERSION),
                );
                if version.is_supported() {
                    let offered = match feature {
                        Feature::PauseAndPlay => self.pause_and_play_offered,
                        _ => self.quick_suspend_offered,
                    };
                    self.native_feature(offered, None)
                } else {
                    version
                }
            }
            Feature::TargetedQuit | Feature::TargetedEnd => {
                if self.paired && self.game_quit_target.is_some() {
                    let offered = if feature == Feature::TargetedEnd {
                        self.targeted_end_offered
                    } else {
                        self.targeted_quit_offered
                    };
                    self.native_feature(offered, None)
                } else {
                    Availability::NEVER
                }
            }
            // Both: serverinfo says the host keeps clips, the native API that this device may.
            Feature::StreamDvr => {
                let serverinfo = self.serverinfo_version_known(
                    self.stream_dvr_version,
                    rubylight_protocol::stream_dvr::SERVERINFO_VERSION as i32,
                );
                if serverinfo.is_supported() {
                    self.native_feature(self.stream_dvr_offered, None)
                } else {
                    serverinfo
                }
            }
            // Both halves: the serverinfo field says the host has it on, the native feature
            // that this device may fetch its wake bundle.
            Feature::AwayWakeRelay => {
                let version = self.serverinfo_version(self.away_wake_relay_version);
                if version.is_supported() {
                    self.native_feature(self.wake_relay_offered, None)
                } else {
                    version
                }
            }
            Feature::StreamDoctorV2 => self.native_feature(self.stream_doctor_offered, None),
            // Read before a launch, from serverinfo; the native feature says the same.
            Feature::LaunchCurtain if self.launch_curtain_offered => Availability::Supported,
            Feature::LaunchCurtain => self.serverinfo_version(self.launch_curtain_version),
            Feature::AutoRateCheck if self.auto_rate_check_offered => Availability::Supported,
            Feature::AutoRateCheck => {
                self.serverinfo_version_known(self.auto_rate_check_version, 1)
            }
            Feature::HeadphoneSurround => {
                self.native_feature(self.headphone_surround_offered, None)
            }
            Feature::HubSync => self.native_feature(self.hub_sync_offered, None),
            // Proven by both serverinfo PartyAudioVersion 1 (the known version) and native `audio.party`.
            Feature::PartyAudio => {
                let serverinfo = self.serverinfo_version_known(
                    self.party_audio_version,
                    i32::from(rubylight_protocol::party_audio::SERVERINFO_VERSION),
                );
                if serverinfo.is_supported() {
                    self.native_feature(self.party_audio_offered, None)
                } else {
                    serverinfo
                }
            }
            Feature::Gf16Fec => self.serverinfo_version(self.fec_gf16_version),
            Feature::HiResPcm | Feature::AudioRedundancy => {
                let v1 = i32::from(rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION_V1);
                let v2 = i32::from(rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION);
                if (v1..=v2).contains(&self.audio_hires_pcm_version) {
                    Availability::Supported
                } else if self.audio_hires_pcm_version > v2 {
                    Availability::Unsupported(Some(Reason::UpdateHost))
                } else {
                    self.absent(false)
                }
            }
            Feature::PakePairing => self.serverinfo_version(self.pairing_pake_version),
            Feature::ChaChaCipher => self.serverinfo_bits(
                self.session_ciphers,
                rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305,
            ),
            Feature::AeadAudio => self.serverinfo_bits(
                self.session_ciphers,
                rubylight_protocol::session_cipher::MASK_AEAD_AUDIO_MIC,
            ),
            Feature::AckedLtr => self.serverinfo_version(self.ltr_ack_version),
            Feature::InputRepeat => self.serverinfo_version(self.input_repeat_version),
            Feature::HdrCalibration => self.serverinfo_version(self.hdr_calibration_version),
            Feature::GamepadOverride => self.serverinfo_version(self.gamepad_override_version),
            // Informational pre-pairing guidance copy: the explicit known serverinfo version
            // alone, even unpaired, with no permission or native API half.
            // A newer guide means we don't know the new console, so don't tell
            // the user to update a PC that's already newer than this client.
            Feature::PairingGuide if self.pairing_guide_version == 1 => Availability::Supported,
            Feature::PairingGuide => self.absent(false),
            // Both halves: the current native listing and a paired native v1 caller with live
            // View streams. Launch and Host control never substitute for the listing.
            Feature::WorkstationWorkspaces => self.native_feature(
                self.workstation_workspaces_offered,
                (!self.view_permission).then_some(Reason::ViewPermission),
            ),
            Feature::WorkstationDesktopInput => self.native_feature(
                self.workstation_desktop_input_offered,
                (!self.view_permission).then_some(Reason::ViewPermission),
            ),
            Feature::WorkstationControl => self.native_feature(
                self.workstation_control_offered,
                (!self.view_permission).then_some(Reason::ViewPermission),
            ),
            Feature::WifiKeepAwake => self.serverinfo_version(self.wifi_keepawake_version),
            Feature::PrivacyCurtain => self.native_feature(self.privacy_curtain_offered, None),
            Feature::MonitorSwitch => self.native_feature(self.monitor_switch_offered, None),
            Feature::LaunchMonitor => self.native_feature(self.launch_monitor_offered, None),
            Feature::FrameGeneration => self.native_feature(self.frame_generation_offered, None),
            Feature::DvrDownload => self.native_feature(self.dvr_download_offered, None),
            Feature::WorkstationAgent => self.native_feature(self.workstation_agent_offered, None),
            Feature::GameUpdates => self.native_feature(self.game_updates_offered, None),
            Feature::GuestsChanged => self.serverinfo_version_known(
                self.guests_changed_version,
                i32::from(rubylight_protocol::guests_changed::SERVERINFO_VERSION),
            ),
            Feature::GuestLaunch => self.serverinfo_version(self.guest_launch_version),
            Feature::ScreenChange => self.serverinfo_version_known(
                self.screen_change_version,
                i32::from(rubylight_protocol::screen_change::SERVERINFO_VERSION),
            ),
            Feature::VpnAddresses => {
                if self.vpn_addresses_offered {
                    Supported
                } else {
                    self.absent(false)
                }
            }
        }
    }

    /// A serverinfo mask with any of `bits` set; a missing field is `absent(false)`.
    fn serverinfo_bits(&self, mask: i32, bits: u8) -> Availability {
        if mask >= 0 && mask & i32::from(bits) != 0 {
            Availability::Supported
        } else {
            self.absent(false)
        }
    }

    /// A serverinfo version of 1 or later; a missing field is `absent(false)`.
    fn serverinfo_version(&self, version: i32) -> Availability {
        if version >= 1 {
            Availability::Supported
        } else {
            self.absent(false)
        }
    }

    /// A serverinfo version for a feature whose decoder accepts only the
    /// version it parses (Party Audio, Stream DVR and Quick Suspend decode
    /// exactly their version 1; the Hi-Res PCM field carries the version
    /// this crate speaks): the known version is `Supported`, a newer one is
    /// `Unsupported(UpdateHost)` following the FrameWarp arm above, so a
    /// future host's version 2 never shows `Supported` and then drops
    /// silently in the decoder. An absent or older field is `absent(false)`,
    /// as [`Self::serverinfo_version`]. Features whose messages document
    /// trailing-bytes-only evolution (keyboard layout, USB, a rate-change
    /// result) keep `serverinfo_version`: their decoders read a later
    /// version's prefix fields and ignore the rest.
    fn serverinfo_version_known(&self, version: i32, known: i32) -> Availability {
        if version == known {
            Availability::Supported
        } else if version > known {
            Availability::Unsupported(Some(Reason::UpdateHost))
        } else {
            self.absent(false)
        }
    }

    /// A native feature: the native API, then its capabilities, the feature, and `refused`
    /// when the device lacks its permission.
    fn native_feature(&self, offered: bool, refused: Option<Reason>) -> Availability {
        let native = self.availability(Feature::NativeApi);
        if !native.is_supported() {
            native
        } else if !self.native_capabilities {
            Availability::Unknown
        } else if !offered {
            Availability::NEVER
        } else if refused.is_some() {
            Availability::Unsupported(refused)
        } else {
            Availability::Supported
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rubylight_evidence() -> Evidence {
        Evidence {
            rust_host_version: Some("3.0.0".into()),
            paired: true,
            native_api_version: 1,
            native_capabilities: true,
            ..Default::default()
        }
    }

    /// VRR is honoured only on a virtual display, so `HostVrr` follows the
    /// virtual display's support, unlike the session features beside it.
    #[test]
    fn host_vrr_needs_a_supported_virtual_display() {
        let mut evidence = rubylight_evidence();
        assert_eq!(
            evidence.availability(Feature::HostVrr),
            Availability::Unsupported(None),
            "no virtual display evidence"
        );
        assert_eq!(
            evidence.availability(Feature::RemoteSessionTiles),
            Availability::Supported
        );

        evidence.virtual_display_capable = Some(true);
        evidence.virtual_display_driver_ready = Some(false);
        assert_eq!(
            evidence.availability(Feature::HostVrr),
            Availability::Unsupported(None),
            "virtual display driver not ready"
        );

        evidence.virtual_display_driver_ready = Some(true);
        assert_eq!(
            evidence.availability(Feature::HostVrr),
            Availability::Supported
        );

        evidence.virtual_display_capable = Some(false);
        assert_eq!(
            evidence.availability(Feature::HostVrr),
            Availability::Unsupported(None),
            "virtual display off"
        );
    }

    /// A serverinfo version newer than the one this client parses is
    /// `UpdateHost`, never `Supported`-then-silently-dropped by the decoder.
    #[test]
    fn a_newer_serverinfo_version_is_update_host_not_supported() {
        let update = Availability::Unsupported(Some(Reason::UpdateHost));
        let mut evidence = rubylight_evidence();

        evidence.audio_hires_pcm_version = 1;
        assert_eq!(
            evidence.availability(Feature::HiResPcm),
            Availability::Supported
        );
        assert_eq!(
            evidence.availability(Feature::AudioRedundancy),
            Availability::Supported
        );
        evidence.audio_hires_pcm_version = 2;
        assert_eq!(
            evidence.availability(Feature::HiResPcm),
            Availability::Supported
        );
        assert_eq!(
            evidence.availability(Feature::AudioRedundancy),
            Availability::Supported
        );
        evidence.audio_hires_pcm_version = 3;
        assert_eq!(evidence.availability(Feature::HiResPcm), update);
        assert_eq!(evidence.availability(Feature::AudioRedundancy), update);

        evidence.party_audio_version = 1;
        evidence.party_audio_offered = true;
        assert_eq!(
            evidence.availability(Feature::PartyAudio),
            Availability::Supported
        );
        evidence.party_audio_version = 2;
        assert_eq!(evidence.availability(Feature::PartyAudio), update);

        evidence.stream_dvr_version = 1;
        evidence.stream_dvr_offered = true;
        assert_eq!(
            evidence.availability(Feature::StreamDvr),
            Availability::Supported
        );
        evidence.stream_dvr_version = 2;
        assert_eq!(evidence.availability(Feature::StreamDvr), update);

        evidence.quick_suspend_version = 1;
        evidence.quick_suspend_offered = true;
        assert_eq!(
            evidence.availability(Feature::QuickSuspend),
            Availability::Supported
        );
        evidence.quick_suspend_version = 2;
        assert_eq!(evidence.availability(Feature::QuickSuspend), update);
    }
}
