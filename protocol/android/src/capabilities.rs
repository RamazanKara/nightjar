//! JNI bridge for `com.limelight.nvstream.http.HostCapabilities` (`NightjarJni.capabilitiesCall`).
//!
//! Hydrates Java's immutable `HostCapabilities` value wrapper in a single JSON round-trip using
//! `nightjar_policy::http::{HostCapabilities, NativeCapabilities}` so host parsing, capability
//! rules, and `"v": 1` JSON validation live exclusively in Rust.

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use nightjar_policy::http::{
    Availability, Evidence, Family, Feature, HostCapabilities, NativeCapabilities, Reason,
    parse_rubylight_version,
};
use rubylight_protocol::nvidia_enhance::{RTX_HDR, RTX_VIDEO};
use serde_json::{Map, Value, json};

use crate::native_api;

fn family_name(family: Family) -> &'static str {
    use Family::*;
    match family {
        GameStream => "GAMESTREAM",
        Sunshine => "SUNSHINE",
        Apollo => "APOLLO",
        Vibepollo => "VIBEPOLLO",
        Rubylight => "RUBYLIGHT",
        Unknown => "UNKNOWN",
    }
}

fn feature_key(feature: Feature) -> &'static str {
    match feature {
        Feature::Permissions => "permissions",
        Feature::OtpPairing => "otp_pairing",
        Feature::Clipboard => "clipboard",
        Feature::ServerCommands => "server_commands",
        Feature::AppUuids => "app_uuids",
        Feature::LaunchByUuid => "launch_by_uuid",
        Feature::VirtualDisplay => "virtual_display",
        Feature::VirtualDisplayHdr => "virtual_display_hdr",
        Feature::HostDisplayModes => "host_display_modes",
        Feature::DisplayScale => "display_scale",
        Feature::FractionalRefresh => "fractional_refresh",
        Feature::HostVrr => "host_vrr",
        Feature::RuntimeBitrate => "runtime_bitrate",
        Feature::PyroWave => "pyrowave",
        Feature::PyroWaveRecords => "pyrowave_records",
        Feature::PyroWaveBandwidthProbe => "pyrowave_bandwidth_probe",
        Feature::HardwareMetrics => "hardware_metrics",
        Feature::NetworkPath => "network_path",
        Feature::FrameLimiterStatus => "frame_limiter_status",
        Feature::ControllerPreparation => "controller_preparation",
        Feature::RemoteSessionTiles => "remote_session_tiles",
        Feature::HostConfirmsReplacement => "host_confirms_replacement",
        Feature::HostTiming => "host_timing",
        Feature::WebUi => "web_ui",
        Feature::CursorShape => "cursor_shape",
        Feature::AutomaticMouse => "automatic_mouse",
        Feature::FrameWarp => "frame_warp",
        Feature::MotionCover => "motion_cover",
        Feature::NativeApi => "native_api",
        Feature::Sleep => "sleep",
        Feature::PcRestart => "pc_restart",
        Feature::PcShutdown => "pc_shutdown",
        Feature::PcHibernate => "pc_hibernate",
        Feature::HostUpdate => "host_update",
        Feature::PairingApprove => "pairing_approve",
        Feature::AwayWakeRelay => "away_wake_relay",
        Feature::FileUpload => "file_upload",
        Feature::FileDownload => "file_download",
        Feature::DolbyVision => "dolby_vision",
        Feature::Hlg => "hlg",
        Feature::ClientFec => "client_fec",
        Feature::BandwidthProbe => "bandwidth_probe",
        Feature::UsbForwarding => "usb_forwarding",
        Feature::AudioPassthrough => "audio_passthrough",
        Feature::Surround714 => "surround_714",
        Feature::TextInput => "text_input",
        Feature::ClientKeyboardLayout => "client_keyboard_layout",
        Feature::PenBarrelRoll => "pen_barrel_roll",
        Feature::ControllerIdentity => "controller_identity",
        Feature::PipelineRates => "pipeline_rates",
        Feature::SecondScreen => "second_screen",
        Feature::ImageClipboard => "image_clipboard",
        Feature::SharedFolders => "shared_folders",
        Feature::Coop => "coop",
        Feature::MicOnly => "mic_only",
        Feature::SpeakersOnly => "speakers_only",
        Feature::ContinueHere => "continue_here",
        Feature::InternetPlay => "internet_play",
        Feature::QuickSuspend => "quick_suspend",
        Feature::PauseAndPlay => "pause_and_play",
        Feature::TargetedQuit => "targeted_quit",
        Feature::TargetedEnd => "targeted_end",
        Feature::StreamDvr => "stream_dvr",
        Feature::StreamDoctorV2 => "stream_doctor_v2",
        Feature::LaunchCurtain => "launch_curtain",
        Feature::AutoRateCheck => "auto_rate_check",
        Feature::HeadphoneSurround => "headphone_surround",
        Feature::HubSync => "hub_sync",
        Feature::PartyAudio => "party_audio",
        Feature::Gf16Fec => "gf16_fec",
        Feature::HiResPcm => "hi_res_pcm",
        Feature::AudioRedundancy => "audio_redundancy",
        Feature::PakePairing => "pake_pairing",
        Feature::ChaChaCipher => "chacha_cipher",
        Feature::AeadAudio => "aead_audio",
        Feature::AckedLtr => "acked_ltr",
        Feature::InputRepeat => "input_repeat",
        Feature::HdrCalibration => "hdr_calibration",
        Feature::GamepadOverride => "gamepad_override",
        Feature::WorkstationWorkspaces => "workstation_workspaces",
        Feature::WorkstationControl => "workstation_control",
        Feature::WorkstationDesktopInput => "workstation_desktop_input",
        Feature::PairingGuide => "pairing_guide",
        Feature::WifiKeepAwake => "wifi_keep_awake",
        Feature::PrivacyCurtain => "privacy_curtain",
        Feature::MonitorSwitch => "monitor_switch",
        Feature::LaunchMonitor => "launch_monitor",
        Feature::FrameGeneration => "frame_generation",
        Feature::DvrDownload => "dvr_download",
        Feature::WorkstationAgent => "workstation_agent",
        Feature::GameUpdates => "game_updates",
        Feature::GuestLaunch => "guest_launch",
        Feature::VpnAddresses => "vpn_addresses",
        Feature::ScreenChange => "screen_change",
        Feature::GuestsChanged => "guests_changed",
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::UpdateHost => "UPDATE_HOST",
        Reason::Pair => "PAIR",
        Reason::ViewPermission => "VIEW_PERMISSION",
        Reason::ClipboardPermission => "CLIPBOARD_PERMISSION",
        Reason::CommandPermission => "COMMAND_PERMISSION",
        Reason::NoCommands => "NO_COMMANDS",
        Reason::VirtualDisplayOff => "VIRTUAL_DISPLAY_OFF",
        Reason::VirtualDisplayDriver => "VIRTUAL_DISPLAY_DRIVER",
        Reason::HardwareMetricsOff => "HARDWARE_METRICS_OFF",
        Reason::SleepPermission => "SLEEP_PERMISSION",
        Reason::RestartShutdownPermission => "RESTART_SHUTDOWN_PERMISSION",
        Reason::PairingApprovePermission => "PAIRING_APPROVE_PERMISSION",
        Reason::FilePermission => "FILE_PERMISSION",
        Reason::UsbPermission => "USB_PERMISSION",
        Reason::UsbSetup => "USB_SETUP",
        Reason::FolderPermission => "FOLDER_PERMISSION",
    }
}

pub(crate) fn snapshot(caps: &HostCapabilities) -> Value {
    let target = caps.quit_target();
    let mut features = Map::new();
    for &feature in &Feature::ALL {
        let entry = match caps.availability(feature) {
            Availability::Supported => json!({"state": "supported"}),
            Availability::Unknown => json!({"state": "unknown"}),
            Availability::Unsupported(reason) => json!({
                "state": "unsupported",
                "reason": reason.map(reason_name),
            }),
        };
        features.insert(feature_key(feature).to_owned(), entry);
    }
    let curtain_modes: Vec<&'static str> = caps
        .privacy_curtain_modes()
        .into_iter()
        .filter_map(|mode| match mode {
            nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode::Blank => {
                Some("blank")
            }
            nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode::Poster => {
                Some("poster")
            }
            _ => None,
        })
        .collect();
    json!({
        "json": caps.to_versioned_json(),
        "family": family_name(caps.family()),
        "host_version": caps.host_version(),
        "internet_play_version": caps.internet_play_version().unwrap_or(i32::MIN),
        "native_api_version": caps.native_api_version(),
        "hdr_formats": caps.hdr_formats(),
        "max_video_packet": caps.max_video_packet(),
        "nvidia_enhancements": caps.nvidia_enhancements(),
        "native_features": caps.native_features(),
        "targeted_quit": caps.targeted_quit(),
        "game_quit_target": target.as_ref().map(ToString::to_string),
        "game_quit_app_id": target.map(|target| target.app_id),
        "game_is_desktop": caps.runs_desktop(),
        "offers_rtx_hdr": caps.offers_enhancement(RTX_HDR),
        "offers_rtx_video": caps.offers_enhancement(RTX_VIDEO),
        "one_byte_server_commands": caps.one_byte_server_commands(),
        "supports_client_wireless_hint": caps.supports_client_wireless_hint(),
        "virtual_display_default": caps.virtual_display_default(),
        "may_probe_foundation_abr": caps.may_probe_foundation_abr(),
        "enhancements": caps.enhancement_parameters(None, None),
        "privacy_curtain_modes": curtain_modes,
        "features": Value::Object(features),
    })
}

fn parse_native(json_str: &str) -> Result<NativeCapabilities, String> {
    serde_json::from_str::<NativeCapabilities>(json_str)
        .map_err(|e| format!("invalid native capabilities: {e}"))
}

pub fn call(request: Option<&str>) -> String {
    let Some(request) = request else {
        return json!({"error": "invalid", "message": "request is null"}).to_string();
    };
    let req: Value = match serde_json::from_str(request) {
        Ok(value) => value,
        Err(e) => return json!({"error": "json", "message": e.to_string()}).to_string(),
    };
    match req.get("op").and_then(Value::as_str) {
        Some("unknown") => json!({"ok": snapshot(&HostCapabilities::UNKNOWN)}).to_string(),
        Some("from_xml") => {
            let xml = req.get("xml").and_then(Value::as_str).unwrap_or_default();
            match HostCapabilities::from_server_info_xml(xml) {
                Ok(caps) => json!({"ok": snapshot(&caps)}).to_string(),
                Err(e) => json!({"error": "malformed", "message": e.to_string()}).to_string(),
            }
        }
        Some("from_json") => {
            let Some(raw) = req.get("json").and_then(Value::as_str) else {
                return json!({"error": "json", "message": "missing capabilities json"})
                    .to_string();
            };
            match Evidence::from_versioned_json(raw) {
                Some(ev) => {
                    json!({"ok": snapshot(&HostCapabilities::from_evidence(ev))}).to_string()
                }
                None => {
                    json!({"error": "json", "message": "invalid capabilities json"}).to_string()
                }
            }
        }
        Some("with_native") => {
            let Some(native_raw) = req.get("native").and_then(Value::as_str) else {
                return json!({"error": "json", "message": "missing native json"}).to_string();
            };
            let native = match parse_native(native_raw) {
                Ok(n) => n,
                Err(msg) => return json!({"error": "json", "message": msg}).to_string(),
            };
            let base = match req.get("caps").and_then(Value::as_str) {
                Some(caps_raw) => HostCapabilities::from_versioned_json(caps_raw),
                None => HostCapabilities::UNKNOWN,
            };
            json!({"ok": snapshot(&base.with_native(&native))}).to_string()
        }
        Some("enhancement_parameters") => {
            let base = match req.get("caps").and_then(Value::as_str) {
                Some(caps_raw) => HostCapabilities::from_versioned_json(caps_raw),
                None => HostCapabilities::UNKNOWN,
            };
            let rtx_hdr = req.get("rtx_hdr").and_then(Value::as_bool);
            let rtx_video = req.get("rtx_video").and_then(Value::as_bool);
            json!({"ok": base.enhancement_parameters(rtx_hdr, rtx_video)}).to_string()
        }
        Some("parse_rubylight_version") => {
            let version = req
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let parsed = parse_rubylight_version(version).map(|v| json!([v[0], v[1], v[2], v[3]]));
            json!({"ok": parsed}).to_string()
        }
        _ => json!({"error": "invalid", "message": "unknown capabilities op"}).to_string(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeCapabilitiesCall(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = native_api::string(&mut env, &request);
    let reply = call(request.as_deref());
    match env.new_string(reply) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_xml_and_json_round_trip_new_fields() {
        let xml = r#"<root status_code="200"><appversion>7.1.431.-1</appversion><PairStatus>1</PairStatus>
            <RustHostVersion>3.0.0</RustHostVersion><Permission>4294967295</Permission>
            <NativeApiVersion>1</NativeApiVersion><GamepadOverrideVersion>1</GamepadOverrideVersion>
            <WifiKeepAwakeVersion>1</WifiKeepAwakeVersion>
        </root>"#;
        let out: Value = serde_json::from_str(&call(Some(
            &json!({"op": "from_xml", "xml": xml}).to_string(),
        )))
        .unwrap();
        let caps_json = out["ok"]["json"].as_str().unwrap();
        let native_json = json!({
            "api_version": 1,
            "host": {"name": "RL", "version": "3.0.0", "unique_id": "rl"},
            "features": [
                "power.restart",
                "power.shutdown",
                "update",
                "pairing.approve",
                "session.privacy_curtain",
                "session.monitor_switch",
                "session.frame_generation",
                "stream.dvr.download",
                "workstation_agent"
            ],
            "permissions": {
                "list": true,
                "view": true,
                "launch": true,
                "host_control": true,
                "restart_shutdown": true,
                "pairing_approve": true
            }
        })
        .to_string();
        let out: Value = serde_json::from_str(&call(Some(
            &json!({"op": "with_native", "caps": caps_json, "native": native_json}).to_string(),
        )))
        .unwrap();
        let ok = &out["ok"];
        assert_eq!(ok["family"], "RUBYLIGHT");
        assert_eq!(ok["features"]["pc_restart"]["state"], "supported");
        assert_eq!(ok["features"]["pc_shutdown"]["state"], "supported");
        assert_eq!(ok["features"]["host_update"]["state"], "supported");
        assert_eq!(ok["features"]["pairing_approve"]["state"], "supported");
        assert_eq!(ok["features"]["gamepad_override"]["state"], "supported");
        assert_eq!(ok["features"]["wifi_keep_awake"]["state"], "supported");
        assert_eq!(ok["features"]["privacy_curtain"]["state"], "supported");
        assert_eq!(ok["privacy_curtain_modes"], json!(["blank", "poster"]));
        assert_eq!(ok["features"]["monitor_switch"]["state"], "supported");
        assert_eq!(ok["features"]["frame_generation"]["state"], "supported");
        assert_eq!(ok["features"]["dvr_download"]["state"], "supported");
        assert_eq!(ok["features"]["workstation_agent"]["state"], "supported");

        let round_json = ok["json"].as_str().unwrap();
        let round: Value = serde_json::from_str(&call(Some(
            &json!({"op": "from_json", "json": round_json}).to_string(),
        )))
        .unwrap();
        assert_eq!(round["ok"]["features"]["pc_restart"]["state"], "supported");
        assert_eq!(
            round["ok"]["features"]["gamepad_override"]["state"],
            "supported"
        );
        assert_eq!(
            round["ok"]["features"]["wifi_keep_awake"]["state"],
            "supported"
        );
        assert_eq!(
            round["ok"]["features"]["privacy_curtain"]["state"],
            "supported"
        );
        assert_eq!(
            round["ok"]["privacy_curtain_modes"],
            json!(["blank", "poster"])
        );

        // Mac host: omits `session.privacy_curtain` from `features`, sends `privacy_curtain_modes: ["blank"]`.
        let mac_native = json!({
            "api_version": 1,
            "host": {"name": "Mac", "version": "8.3.0", "unique_id": "mac"},
            "features": ["library"],
            "privacy_curtain_modes": ["blank"],
            "permissions": {
                "list": true,
                "view": true,
                "launch": true,
                "host_control": false
            }
        })
        .to_string();
        let mac_out: Value = serde_json::from_str(&call(Some(
            &json!({"op": "with_native", "caps": caps_json, "native": mac_native}).to_string(),
        )))
        .unwrap();
        assert_eq!(
            mac_out["ok"]["features"]["privacy_curtain"]["state"],
            "supported"
        );
        assert_eq!(mac_out["ok"]["privacy_curtain_modes"], json!(["blank"]));
        let mac_round: Value = serde_json::from_str(&call(Some(
            &json!({"op": "from_json", "json": mac_out["ok"]["json"].as_str().unwrap()})
                .to_string(),
        )))
        .unwrap();
        assert_eq!(mac_round["ok"]["privacy_curtain_modes"], json!(["blank"]));
        assert_eq!(
            round["ok"]["features"]["monitor_switch"]["state"],
            "supported"
        );
        assert_eq!(
            round["ok"]["features"]["dvr_download"]["state"],
            "supported"
        );
        assert_eq!(
            round["ok"]["features"]["workstation_agent"]["state"],
            "supported"
        );
    }

    #[test]
    fn workstation_workspaces_needs_current_listing_and_live_view_permission() {
        let xml = r#"<root status_code="200"><PairStatus>1</PairStatus>
            <RustHostVersion>8.0.0</RustHostVersion><Permission>4294967295</Permission>
            <NativeApiVersion>1</NativeApiVersion>
        </root>"#;
        let out: Value = serde_json::from_str(&call(Some(
            &json!({"op": "from_xml", "xml": xml}).to_string(),
        )))
        .unwrap();
        let caps_json = out["ok"]["json"].as_str().unwrap().to_owned();
        let with_native = |features: &str, view: bool, launch: bool, host_control: bool| -> Value {
            let native = json!({
                "api_version": 1,
                "host": {"name": "RL", "version": "8.0.0", "unique_id": "rl"},
                "features": if features.is_empty() { vec![] } else { vec![features] },
                "permissions": {
                    "list": true,
                    "view": view,
                    "launch": launch,
                    "host_control": host_control
                }
            })
            .to_string();
            serde_json::from_str(&call(Some(
                &json!({"op": "with_native", "caps": caps_json.as_str(), "native": native})
                    .to_string(),
            )))
            .unwrap()
        };
        let advertised = with_native("workstation.workspaces.v1", true, false, false);
        assert_eq!(
            advertised["ok"]["features"]["workstation_workspaces"]["state"],
            "supported"
        );
        let unsupported = with_native("", true, true, true);
        assert_eq!(
            unsupported["ok"]["features"]["workstation_workspaces"]["state"],
            "unsupported"
        );
        assert!(unsupported["ok"]["features"]["workstation_workspaces"]["reason"].is_null());
        let lost_view = with_native("workstation.workspaces.v1", false, true, true);
        assert_eq!(
            lost_view["ok"]["features"]["workstation_workspaces"]["state"],
            "unsupported"
        );
        assert_eq!(
            lost_view["ok"]["features"]["workstation_workspaces"]["reason"],
            "VIEW_PERMISSION"
        );
    }

    #[test]
    fn pairing_guide_wire_projection_is_available_unpaired_only_on_known_version() {
        let snapshot = |xml: &str| -> Value {
            let out: Value = serde_json::from_str(&call(Some(
                &json!({"op": "from_xml", "xml": xml}).to_string(),
            )))
            .unwrap();
            out["ok"].clone()
        };
        let unpaired = snapshot(
            r#"<root status_code="200"><PairStatus>0</PairStatus><Permission>0</Permission>
                <RustHostVersion>3.1.0</RustHostVersion><PairingGuide>1</PairingGuide></root>"#,
        );
        assert_eq!(unpaired["features"]["pairing_guide"]["state"], "supported");
        assert!(unpaired["features"]["pairing_guide"]["reason"].is_null());
        let round_json = unpaired["json"].as_str().unwrap().to_owned();
        let round: Value = serde_json::from_str(&call(Some(
            &json!({"op": "from_json", "json": round_json}).to_string(),
        )))
        .unwrap();
        assert_eq!(
            round["ok"]["features"]["pairing_guide"]["state"],
            "supported"
        );

        let known_host = r#"<root status_code="200"><RustHostVersion>3.1.0</RustHostVersion>"#;
        for bad in ["0", "-1", "bad", "", "65536"] {
            let xml = format!("{known_host}<PairingGuide>{bad}</PairingGuide></root>");
            let caps = snapshot(&xml);
            assert_eq!(
                caps["features"]["pairing_guide"]["state"], "unsupported",
                "{bad}"
            );
            assert!(
                caps["features"]["pairing_guide"]["reason"].is_null(),
                "{bad}"
            );
        }
        let absent = snapshot(&format!("{known_host}</root>"));
        assert_eq!(absent["features"]["pairing_guide"]["state"], "unsupported");
        let newer = snapshot(&format!(
            "{known_host}<PairingGuide>2</PairingGuide></root>"
        ));
        assert_eq!(newer["features"]["pairing_guide"]["state"], "unsupported");
        assert!(newer["features"]["pairing_guide"]["reason"].is_null());
        let unknown =
            snapshot(r#"<root status_code="200"><appversion>7.1.431.0</appversion></root>"#);
        assert_eq!(unknown["features"]["pairing_guide"]["state"], "unknown");
        let unknown_caps: Value =
            serde_json::from_str(&call(Some(&json!({"op": "unknown"}).to_string()))).unwrap();
        assert_eq!(
            unknown_caps["ok"]["features"]["pairing_guide"]["state"],
            "unknown"
        );
    }

    #[test]
    fn with_native_on_unknown_still_validates_malformed_json() {
        let out: Value = serde_json::from_str(&call(Some(
            &json!({"op": "with_native", "caps": null, "native": "not json"}).to_string(),
        )))
        .unwrap();
        assert_eq!(out["error"], "json");
    }

    #[test]
    fn family_name_matches_expected_uppercase_variants() {
        assert_eq!(family_name(Family::GameStream), "GAMESTREAM");
        assert_eq!(family_name(Family::Sunshine), "SUNSHINE");
        assert_eq!(family_name(Family::Apollo), "APOLLO");
        assert_eq!(family_name(Family::Vibepollo), "VIBEPOLLO");
        assert_eq!(family_name(Family::Rubylight), "RUBYLIGHT");
        assert_eq!(family_name(Family::Unknown), "UNKNOWN");
    }
}
