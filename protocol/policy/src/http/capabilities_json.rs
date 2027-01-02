//! Versioned `"v": 1` camelCase JSON serialization for [`Evidence`] and [`HostCapabilities`],
//! matching the host-capability cache format stored by Nightjar Android.

use super::capabilities::{
    Evidence, HostCapabilities, PRIVACY_CURTAIN_BLANK, PRIVACY_CURTAIN_POSTER, PYROWAVE_CODEC_BITS,
    video_packet_offer,
};
use serde_json::{Map, Value};

const JSON_VERSION: i64 = 1;

impl Evidence {
    /// Serializes this evidence to the versioned `"v": 1` camelCase JSON cache format.
    pub fn to_versioned_json(&self) -> String {
        let mut map = Map::new();
        map.insert("v".into(), Value::from(JSON_VERSION));
        map.insert("gameStream".into(), Value::from(self.game_stream));
        map.insert("sunshineVersion".into(), Value::from(self.sunshine_version));
        map.insert("paired".into(), Value::from(self.paired));
        map.insert("permission".into(), Value::from(self.permission));
        map.insert("serverCommands".into(), Value::from(self.server_commands));
        map.insert("pyroWaveFields".into(), Value::from(self.pyrowave_fields));
        map.insert(
            "pyroWaveProbeBytes".into(),
            Value::from(self.pyrowave_probe_bytes),
        );
        map.insert("pyroWaveCodecs".into(), Value::from(self.pyrowave_codecs));
        map.insert("encoderBitrate".into(), Value::from(self.encoder_bitrate));
        map.insert(
            "hardwareMetricsVersion".into(),
            Value::from(self.hardware_metrics_version),
        );
        map.insert(
            "networkPathVersion".into(),
            Value::from(self.network_path_version),
        );
        map.insert(
            "controllerPreparation".into(),
            Value::from(self.controller_preparation),
        );
        map.insert(
            "currentGameUuid".into(),
            Value::from(self.current_game_uuid),
        );
        if let Some(target) = &self.game_quit_target {
            map.insert("gameQuitTarget".into(), Value::from(target.clone()));
        }
        if self.game_is_desktop {
            map.insert("gameIsDesktop".into(), Value::from(true));
        }
        map.insert(
            "cursorShapeVersion".into(),
            Value::from(self.cursor_shape_version),
        );
        map.insert(
            "frameWarpVersion".into(),
            Value::from(self.frame_warp_version),
        );
        map.insert(
            "frameWarpProtocol".into(),
            Value::from(self.frame_warp_protocol),
        );
        map.insert(
            "motionCoverVersion".into(),
            Value::from(self.motion_cover_version),
        );
        map.insert(
            "nativeApiVersion".into(),
            Value::from(self.native_api_version),
        );
        map.insert(
            "powerActionVersion".into(),
            Value::from(self.power_action_version),
        );
        map.insert("sleepSupported".into(), Value::from(self.sleep_supported));
        map.insert("sleepAllowed".into(), Value::from(self.sleep_allowed));
        map.insert(
            "nativeCapabilities".into(),
            Value::from(self.native_capabilities),
        );
        map.insert("filesUpload".into(), Value::from(self.files_upload));
        map.insert("filesDownload".into(), Value::from(self.files_download));
        map.insert(
            "fileUploadPermission".into(),
            Value::from(self.file_upload_permission),
        );
        map.insert(
            "fileDownloadPermission".into(),
            Value::from(self.file_download_permission),
        );
        map.insert("hdrFormats".into(), Value::from(self.hdr_formats));
        map.insert(
            "fecControlVersion".into(),
            Value::from(self.fec_control_version),
        );
        map.insert(
            "bandwidthProbeVersion".into(),
            Value::from(self.bandwidth_probe_version),
        );
        map.insert("audioCodecs".into(), Value::from(self.audio_codecs));
        map.insert("audioLayouts".into(), Value::from(self.audio_layouts));
        map.insert(
            "textInputVersion".into(),
            Value::from(self.text_input_version),
        );
        map.insert(
            "keyboardLayoutVersion".into(),
            Value::from(self.keyboard_layout_version),
        );
        map.insert(
            "penBarrelRollVersion".into(),
            Value::from(self.pen_barrel_roll_version),
        );
        map.insert(
            "controllerIdentityVersion".into(),
            Value::from(self.controller_identity_version),
        );
        map.insert(
            "pipelineRatesVersion".into(),
            Value::from(self.pipeline_rates_version),
        );
        map.insert(
            "displayScaleVersion".into(),
            Value::from(self.display_scale_version),
        );
        map.insert(
            "scrollPointsPerNotch".into(),
            Value::from(self.scroll_points_per_notch),
        );
        map.insert(
            "secondScreenVersion".into(),
            Value::from(self.second_screen_version),
        );
        map.insert(
            "streamDvrVersion".into(),
            Value::from(self.stream_dvr_version),
        );
        map.insert(
            "nvidiaEnhancements".into(),
            Value::from(self.nvidia_enhancements),
        );
        map.insert("maxVideoPacket".into(), Value::from(self.max_video_packet));
        map.insert(
            "hdrDynamicControl".into(),
            Value::from(self.hdr_dynamic_control),
        );
        map.insert("failureReason".into(), Value::from(self.failure_reason));
        map.insert(
            "internetPlayVersion".into(),
            Value::from(self.internet_play_version),
        );
        map.insert(
            "awayWakeRelayVersion".into(),
            Value::from(self.away_wake_relay_version),
        );
        map.insert("usbOffered".into(), Value::from(self.usb_offered));
        map.insert("usbPermission".into(), Value::from(self.usb_permission));
        if let Some(state) = self.usb_state {
            map.insert(
                "usbState".into(),
                serde_json::to_value(state).unwrap_or_default(),
            );
        }
        map.insert(
            "imageClipboardOffered".into(),
            Value::from(self.image_clipboard_offered),
        );
        map.insert("foldersOffered".into(), Value::from(self.folders_offered));
        map.insert(
            "folderPermission".into(),
            Value::from(self.folder_permission),
        );
        map.insert("coopOffered".into(), Value::from(self.coop_offered));
        map.insert("micOnlyOffered".into(), Value::from(self.mic_only_offered));
        map.insert(
            "speakersOnlyOffered".into(),
            Value::from(self.speakers_only_offered),
        );
        map.insert("viewPermission".into(), Value::from(self.view_permission));
        map.insert("restartOffered".into(), Value::from(self.restart_offered));
        map.insert("shutdownOffered".into(), Value::from(self.shutdown_offered));
        map.insert(
            "hibernateOffered".into(),
            Value::from(self.hibernate_offered),
        );
        map.insert(
            "restartShutdownPermission".into(),
            Value::from(self.restart_shutdown_permission),
        );
        map.insert(
            "hibernatePermission".into(),
            Value::from(self.native_sleep_permission),
        );
        map.insert("updateOffered".into(), Value::from(self.update_offered));
        map.insert("pairingOffered".into(), Value::from(self.pairing_offered));
        map.insert(
            "wakeRelayOffered".into(),
            Value::from(self.wake_relay_offered),
        );
        map.insert(
            "pairingPermission".into(),
            Value::from(self.pairing_permission),
        );
        map.insert(
            "continueHereOffered".into(),
            Value::from(self.continue_here_offered),
        );
        map.insert(
            "quickSuspendVersion".into(),
            Value::from(self.quick_suspend_version),
        );
        map.insert(
            "quickSuspendOffered".into(),
            Value::from(self.quick_suspend_offered),
        );
        map.insert(
            "pauseAndPlayOffered".into(),
            Value::from(self.pause_and_play_offered),
        );
        map.insert(
            "targetedQuitOffered".into(),
            Value::from(self.targeted_quit_offered),
        );
        map.insert(
            "targetedEndOffered".into(),
            Value::from(self.targeted_end_offered),
        );
        map.insert(
            "streamDvrOffered".into(),
            Value::from(self.stream_dvr_offered),
        );
        map.insert(
            "streamDoctorOffered".into(),
            Value::from(self.stream_doctor_offered),
        );
        map.insert(
            "launchCurtainVersion".into(),
            Value::from(self.launch_curtain_version),
        );
        map.insert(
            "launchCurtainOffered".into(),
            Value::from(self.launch_curtain_offered),
        );
        map.insert(
            "autoRateCheckVersion".into(),
            Value::from(self.auto_rate_check_version),
        );
        map.insert(
            "autoRateCheckOffered".into(),
            Value::from(self.auto_rate_check_offered),
        );
        map.insert(
            "headphoneSurroundOffered".into(),
            Value::from(self.headphone_surround_offered),
        );
        map.insert("hubSyncOffered".into(), Value::from(self.hub_sync_offered));
        map.insert(
            "partyAudioVersion".into(),
            Value::from(self.party_audio_version),
        );
        map.insert(
            "partyAudioOffered".into(),
            Value::from(self.party_audio_offered),
        );
        map.insert("fecGf16Version".into(), Value::from(self.fec_gf16_version));
        map.insert(
            "audioHiResPcmVersion".into(),
            Value::from(self.audio_hires_pcm_version),
        );
        map.insert(
            "audioHiResMaxRate".into(),
            Value::from(self.audio_hires_max_rate),
        );
        map.insert(
            "pairingPakeVersion".into(),
            Value::from(self.pairing_pake_version),
        );
        map.insert("sessionCiphers".into(), Value::from(self.session_ciphers));
        map.insert("ltrAckVersion".into(), Value::from(self.ltr_ack_version));
        map.insert(
            "inputRepeatVersion".into(),
            Value::from(self.input_repeat_version),
        );
        map.insert(
            "hdrCalibrationVersion".into(),
            Value::from(self.hdr_calibration_version),
        );
        map.insert(
            "gamepadOverrideVersion".into(),
            Value::from(self.gamepad_override_version),
        );
        map.insert(
            "pairingGuideVersion".into(),
            Value::from(self.pairing_guide_version),
        );
        map.insert(
            "wifiKeepAwakeVersion".into(),
            Value::from(self.wifi_keepawake_version),
        );
        map.insert(
            "guestLaunchVersion".into(),
            Value::from(self.guest_launch_version),
        );
        map.insert(
            "screenChangeVersion".into(),
            Value::from(self.screen_change_version),
        );
        map.insert(
            "accessNoticeVersion".into(),
            Value::from(self.access_notice_version),
        );
        map.insert(
            "guestsChangedVersion".into(),
            Value::from(self.guests_changed_version),
        );
        map.insert(
            "vpnAddressesOffered".into(),
            Value::from(self.vpn_addresses_offered),
        );
        map.insert(
            "privacyCurtainOffered".into(),
            Value::from(self.privacy_curtain_offered),
        );
        map.insert(
            "privacyCurtainModes".into(),
            Value::from(self.privacy_curtain_modes),
        );
        map.insert(
            "monitorSwitchOffered".into(),
            Value::from(self.monitor_switch_offered),
        );
        map.insert(
            "launchMonitorOffered".into(),
            Value::from(self.launch_monitor_offered),
        );
        map.insert(
            "frameGenerationOffered".into(),
            Value::from(self.frame_generation_offered),
        );
        map.insert(
            "dvrDownloadOffered".into(),
            Value::from(self.dvr_download_offered),
        );
        map.insert(
            "workstationAgentOffered".into(),
            Value::from(self.workstation_agent_offered),
        );
        map.insert(
            "gameUpdatesOffered".into(),
            Value::from(self.game_updates_offered),
        );
        if let Some(version) = &self.rust_host_version {
            map.insert("rustHostVersion".into(), Value::from(version.as_str()));
        }
        if let Some(v) = self.frame_limiter {
            map.insert("frameLimiter".into(), Value::from(v));
        }
        if let Some(v) = self.virtual_display_capable {
            map.insert("virtualDisplayCapable".into(), Value::from(v));
        }
        if let Some(v) = self.virtual_display_default {
            map.insert("virtualDisplayDefault".into(), Value::from(v));
        }
        if let Some(v) = self.virtual_display_driver_ready {
            map.insert("virtualDisplayDriverReady".into(), Value::from(v));
        }
        if let Some(v) = self.virtual_display_hdr_capable {
            map.insert("virtualDisplayHdrCapable".into(), Value::from(v));
        }
        Value::Object(map).to_string()
    }

    /// Parses a versioned `"v": 1` cache JSON, returning `None` if missing required fields,
    /// malformed, or of an unsupported version.
    pub fn from_versioned_json(json: &str) -> Option<Self> {
        let Value::Object(obj) = serde_json::from_str::<Value>(json).ok()? else {
            return None;
        };
        if obj.get("v").and_then(Value::as_i64) != Some(JSON_VERSION) {
            return None;
        }
        let req_bool = |k: &str| obj.get(k)?.as_bool();
        let req_i64 = |k: &str| obj.get(k)?.as_i64();
        let req_i32 = |k: &str| i32::try_from(req_i64(k)?).ok();
        let opt_i32 = |k: &str, default: i32| -> Option<i32> {
            match obj.get(k) {
                None => Some(default),
                Some(v) => i32::try_from(v.as_i64()?).ok(),
            }
        };
        let opt_bool = |k: &str| -> Option<bool> {
            match obj.get(k) {
                None => Some(false),
                Some(v) => v.as_bool(),
            }
        };
        let opt_tri = |k: &str| -> Option<Option<bool>> {
            match obj.get(k) {
                None => Some(None),
                Some(v) => Some(Some(v.as_bool()?)),
            }
        };
        let rust_host_version = match obj.get("rustHostVersion") {
            None => None,
            Some(v) => {
                let s = v.as_str()?;
                if s.is_empty() {
                    return None;
                }
                Some(s.to_owned())
            }
        };
        let permission = req_i64("permission")?;
        if !(-1..=0xFFFF_FFFF).contains(&permission) {
            return None;
        }
        let server_commands = u32::try_from(req_i64("serverCommands")?).ok()?;
        let pyrowave_probe_bytes = u32::try_from(req_i64("pyroWaveProbeBytes")?).ok()?;
        let pyrowave_codecs = (req_i64("pyroWaveCodecs")? as u32) & PYROWAVE_CODEC_BITS;
        let max_video_packet = match obj.get("maxVideoPacket") {
            None => 0,
            Some(Value::Number(n)) => video_packet_offer(&n.to_string()),
            Some(Value::String(s)) => video_packet_offer(s),
            Some(_) => 0,
        };
        let nvidia_enhancements =
            (opt_i32("nvidiaEnhancements", 0)? as u8) & rubylight_protocol::nvidia_enhance::ALL;

        Some(Evidence {
            game_stream: req_bool("gameStream")?,
            sunshine_version: req_bool("sunshineVersion")?,
            paired: req_bool("paired")?,
            rust_host_version,
            permission,
            server_commands,
            virtual_display_capable: opt_tri("virtualDisplayCapable")?,
            virtual_display_default: opt_tri("virtualDisplayDefault")?,
            virtual_display_driver_ready: opt_tri("virtualDisplayDriverReady")?,
            virtual_display_hdr_capable: opt_tri("virtualDisplayHdrCapable")?,
            frame_limiter: opt_tri("frameLimiter")?,
            pyrowave_fields: req_bool("pyroWaveFields")?,
            pyrowave_probe_bytes,
            pyrowave_codecs,
            encoder_bitrate: req_bool("encoderBitrate")?,
            hardware_metrics_version: req_i32("hardwareMetricsVersion")?,
            network_path_version: req_i32("networkPathVersion")?,
            controller_preparation: req_bool("controllerPreparation")?,
            current_game_uuid: req_bool("currentGameUuid")?,
            game_quit_target: obj
                .get("gameQuitTarget")
                .and_then(Value::as_str)
                .map(str::to_owned),
            game_is_desktop: opt_bool("gameIsDesktop")?,
            cursor_shape_version: opt_i32("cursorShapeVersion", -1)?,
            frame_warp_version: opt_i32("frameWarpVersion", -1)?,
            frame_warp_protocol: opt_i32("frameWarpProtocol", -1)?,
            motion_cover_version: opt_i32("motionCoverVersion", -1)?,
            native_api_version: opt_i32("nativeApiVersion", -1)?,
            power_action_version: opt_i32("powerActionVersion", -1)?,
            sleep_supported: opt_bool("sleepSupported")?,
            sleep_allowed: opt_bool("sleepAllowed")?,
            native_capabilities: opt_bool("nativeCapabilities")?,
            files_upload: opt_bool("filesUpload")?,
            files_download: opt_bool("filesDownload")?,
            file_upload_permission: opt_bool("fileUploadPermission")?,
            file_download_permission: opt_bool("fileDownloadPermission")?,
            hdr_formats: opt_i32("hdrFormats", -1)?,
            fec_control_version: opt_i32("fecControlVersion", -1)?,
            bandwidth_probe_version: opt_i32("bandwidthProbeVersion", -1)?,
            audio_codecs: opt_i32("audioCodecs", -1)?,
            audio_layouts: opt_i32("audioLayouts", -1)?,
            text_input_version: opt_i32("textInputVersion", -1)?,
            keyboard_layout_version: opt_i32("keyboardLayoutVersion", -1)?,
            pen_barrel_roll_version: opt_i32("penBarrelRollVersion", -1)?,
            controller_identity_version: opt_i32("controllerIdentityVersion", -1)?,
            pipeline_rates_version: opt_i32("pipelineRatesVersion", -1)?,
            display_scale_version: opt_i32("displayScaleVersion", -1)?,
            scroll_points_per_notch: opt_i32("scrollPointsPerNotch", -1)?,
            second_screen_version: opt_i32("secondScreenVersion", -1)?,
            stream_dvr_version: opt_i32("streamDvrVersion", -1)?,
            nvidia_enhancements,
            hdr_dynamic_control: obj
                .get("hdrDynamicControl")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            failure_reason: opt_bool("failureReason")?,
            internet_play_version: opt_i32("internetPlayVersion", -1)?,
            away_wake_relay_version: opt_i32("awayWakeRelayVersion", -1)?,
            usb_offered: opt_bool("usbOffered")?,
            usb_permission: opt_bool("usbPermission")?,
            usb_state: match obj.get("usbState") {
                None => None,
                Some(state) => Some(serde_json::from_value(state.clone()).ok()?),
            },
            image_clipboard_offered: opt_bool("imageClipboardOffered")?,
            folders_offered: opt_bool("foldersOffered")?,
            folder_permission: opt_bool("folderPermission")?,
            coop_offered: opt_bool("coopOffered")?,
            view_permission: opt_bool("viewPermission")?,
            mic_only_offered: opt_bool("micOnlyOffered")?,
            speakers_only_offered: opt_bool("speakersOnlyOffered")?,
            restart_offered: opt_bool("restartOffered")?,
            shutdown_offered: opt_bool("shutdownOffered")?,
            hibernate_offered: opt_bool("hibernateOffered")?,
            restart_shutdown_permission: opt_bool("restartShutdownPermission")?,
            native_sleep_permission: opt_bool("hibernatePermission")?,
            update_offered: opt_bool("updateOffered")?,
            pairing_offered: opt_bool("pairingOffered")?,
            pairing_permission: opt_bool("pairingPermission")?,
            wake_relay_offered: opt_bool("wakeRelayOffered")?,
            continue_here_offered: opt_bool("continueHereOffered")?,
            quick_suspend_version: opt_i32("quickSuspendVersion", -1)?,
            quick_suspend_offered: opt_bool("quickSuspendOffered")?,
            pause_and_play_offered: opt_bool("pauseAndPlayOffered")?,
            targeted_quit_offered: opt_bool("targetedQuitOffered")?,
            targeted_end_offered: opt_bool("targetedEndOffered")?,
            stream_dvr_offered: opt_bool("streamDvrOffered")?,
            stream_doctor_offered: opt_bool("streamDoctorOffered")?,
            launch_curtain_version: opt_i32("launchCurtainVersion", -1)?,
            launch_curtain_offered: opt_bool("launchCurtainOffered")?,
            auto_rate_check_version: opt_i32("autoRateCheckVersion", -1)?,
            auto_rate_check_offered: opt_bool("autoRateCheckOffered")?,
            headphone_surround_offered: opt_bool("headphoneSurroundOffered")?,
            hub_sync_offered: opt_bool("hubSyncOffered")?,
            party_audio_version: opt_i32("partyAudioVersion", -1)?,
            party_audio_offered: opt_bool("partyAudioOffered")?,
            max_video_packet,
            fec_gf16_version: opt_i32("fecGf16Version", -1)?,
            audio_hires_pcm_version: opt_i32("audioHiResPcmVersion", -1)?,
            audio_hires_max_rate: opt_i32("audioHiResMaxRate", 0)?.max(0) as u32,
            pairing_pake_version: opt_i32("pairingPakeVersion", -1)?,
            session_ciphers: opt_i32("sessionCiphers", -1)?,
            ltr_ack_version: opt_i32("ltrAckVersion", -1)?,
            input_repeat_version: opt_i32("inputRepeatVersion", -1)?,
            hdr_calibration_version: opt_i32("hdrCalibrationVersion", -1)?,
            gamepad_override_version: opt_i32("gamepadOverrideVersion", -1)?,
            pairing_guide_version: opt_i32("pairingGuideVersion", -1)?,
            // The Work listing is scoped to a live attachment. Never restore it from disk.
            workstation_workspaces_offered: false,
            workstation_control_offered: false,
            workstation_desktop_input_offered: false,
            wifi_keepawake_version: opt_i32("wifiKeepAwakeVersion", -1)?,
            guest_launch_version: opt_i32("guestLaunchVersion", -1)?,
            screen_change_version: opt_i32("screenChangeVersion", -1)?,
            access_notice_version: opt_i32("accessNoticeVersion", -1)?,
            guests_changed_version: opt_i32("guestsChangedVersion", -1)?,
            vpn_addresses_offered: opt_bool("vpnAddressesOffered")?,
            privacy_curtain_offered: opt_bool("privacyCurtainOffered")?,
            privacy_curtain_modes: match obj.get("privacyCurtainModes") {
                None | Some(Value::Null) => {
                    if opt_bool("privacyCurtainOffered")? {
                        PRIVACY_CURTAIN_BLANK | PRIVACY_CURTAIN_POSTER
                    } else {
                        0
                    }
                }
                Some(value) => u8::try_from(value.as_u64()?).ok()?,
            },
            monitor_switch_offered: opt_bool("monitorSwitchOffered")?,
            launch_monitor_offered: opt_bool("launchMonitorOffered")?,
            frame_generation_offered: opt_bool("frameGenerationOffered")?,
            dvr_download_offered: opt_bool("dvrDownloadOffered")?,
            workstation_agent_offered: opt_bool("workstationAgentOffered")?,
            game_updates_offered: opt_bool("gameUpdatesOffered")?,
        })
    }
}

impl HostCapabilities {
    pub fn to_versioned_json(&self) -> Option<String> {
        self.evidence().map(Evidence::to_versioned_json)
    }

    pub fn from_versioned_json(json: &str) -> Self {
        Evidence::from_versioned_json(json).map_or(Self::UNKNOWN, Self::from_evidence)
    }
}
