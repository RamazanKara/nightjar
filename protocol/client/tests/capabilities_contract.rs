//! The capabilities contract shared with Android. Every serverinfo fixture in
//! `app/src/test/resources/protocol` has an expected-features JSON in its `capabilities/` folder,
//! and both this test and the JUnit `HostCapabilitiesContractTest` assert it, so
//! `HostCapabilities.java` and `http/capabilities.rs` cannot drift apart unnoticed.
//!
//! A feature is `"supported"`, `"unknown"`, `"unsupported"` (nothing on the host changes that) or
//! `"unsupported:<reason>"`. A feature only one side has is an object
//! `{"only": "java" | "rust", "availability": ..., "comment": why}`.
//!
//! A contract with `nativeCapabilities` (the native API's `GET /capabilities` body) applies it
//! after serverinfo, as a client does once that API answered: the file transfer features come
//! from there.

use nightjar_core::http::{Availability, Family, Feature, NativeCapabilities, Reason, ServerInfo};
use serde_json::Value;
use std::collections::BTreeMap;

const PROTOCOL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../app/src/test/resources/protocol"
);

macro_rules! contract {
    ($name:literal) => {
        (
            concat!($name, "-serverinfo.xml"),
            include_str!(concat!(
                "../../../app/src/test/resources/protocol/",
                $name,
                "-serverinfo.xml"
            )),
            include_str!(concat!(
                "../../../app/src/test/resources/protocol/capabilities/",
                $name,
                "-serverinfo.json"
            )),
        )
    };
}

const CONTRACTS: [(&str, &str, &str); 16] = [
    contract!("apollo"),
    contract!("apollo-http"),
    contract!("apollo-input-only"),
    contract!("butterpollo"),
    contract!("butterpollo-viewer"),
    contract!("gamestream"),
    contract!("rubylight"),
    contract!("rubylight-files"),
    contract!("rubylight-files-refused"),
    contract!("rubylight-30"),
    contract!("rubylight-30-refused"),
    contract!("rubylight-dvr"),
    contract!("rubylight-native"),
    contract!("sunshine"),
    contract!("vibepollo"),
    contract!("vibepollo-http"),
];

/// The features only the desktop client has, which the shared JSON does not name: what each fixture
/// must give them, as strictly as the JSON does for the rest.
fn desktop_only(fixture: &str) -> [(&'static str, &'static str); 1] {
    // Picking the monitor a stream starts on: the PC says so in its native capabilities, and no
    // fixture's do.
    let launch_monitor = match fixture {
        "rubylight-native-serverinfo.xml" => "unknown",
        "butterpollo-serverinfo.xml"
        | "butterpollo-viewer-serverinfo.xml"
        | "rubylight-serverinfo.xml" => "unsupported:update_host",
        _ => "unsupported",
    };
    [("launch_monitor", launch_monitor)]
}

/// The contract name of each feature. The match has no wildcard, so a new Rust feature does not
/// compile until it is named here, and then fails every contract until the JSON (or
/// [`desktop_only`]) lists it.
fn feature_name(feature: Feature) -> &'static str {
    match feature {
        Feature::Permissions => "permissions",
        Feature::OtpPairing => "otp_pairing",
        Feature::Clipboard => "clipboard",
        Feature::ServerCommands => "server_commands",
        Feature::AppUuids => "app_uuids",
        Feature::LaunchByUuid => "launch_by_uuid",
        Feature::GuestLaunch => "guest_launch",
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
        Feature::PcRestart => "pc_restart",
        Feature::PcShutdown => "pc_shutdown",
        Feature::PcHibernate => "pc_hibernate",
        Feature::HostUpdate => "host_update",
        Feature::PairingApprove => "pairing_approve",
        Feature::QuickSuspend => "quick_suspend",
        Feature::PauseAndPlay => "pause_and_play",
        Feature::TargetedQuit => "targeted_quit",
        Feature::TargetedEnd => "targeted_end",
        Feature::StreamDvr => "stream_dvr",
        Feature::AwayWakeRelay => "away_wake_relay",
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
        Feature::ScreenChange => "screen_change",
        Feature::GuestsChanged => "guests_changed",
        Feature::VpnAddresses => "vpn_addresses",
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::UpdateHost => "update_host",
        Reason::Pair => "pair",
        Reason::ViewPermission => "view_permission",
        Reason::ClipboardPermission => "clipboard_permission",
        Reason::CommandPermission => "command_permission",
        Reason::NoCommands => "no_commands",
        Reason::VirtualDisplayOff => "virtual_display_off",
        Reason::VirtualDisplayDriver => "virtual_display_driver",
        Reason::HardwareMetricsOff => "hardware_metrics_off",
        Reason::SleepPermission => "sleep_permission",
        Reason::RestartShutdownPermission => "restart_shutdown_permission",
        Reason::PairingApprovePermission => "pairing_approve_permission",
        Reason::FilePermission => "file_permission",
        Reason::UsbPermission => "usb_permission",
        Reason::UsbSetup => "usb_setup",
        Reason::FolderPermission => "folder_permission",
    }
}

fn family_name(family: Family) -> &'static str {
    match family {
        Family::GameStream => "gamestream",
        Family::Sunshine => "sunshine",
        Family::Apollo => "apollo",
        Family::Vibepollo => "vibepollo",
        Family::Rubylight => "rubylight",
        Family::Unknown => "unknown",
    }
}

fn availability_name(availability: Availability) -> String {
    match availability {
        Availability::Supported => "supported".into(),
        Availability::Unknown => "unknown".into(),
        Availability::Unsupported(None) => "unsupported".into(),
        Availability::Unsupported(Some(reason)) => format!("unsupported:{}", reason_name(reason)),
    }
}

/// The features this side must have, with their availability; Java-only ones are left out.
fn expected_for_rust(
    fixture: &str,
    features: &serde_json::Map<String, Value>,
) -> BTreeMap<String, String> {
    let mut expected = BTreeMap::new();
    for (name, value) in features {
        let availability = match value {
            Value::String(availability) => availability,
            Value::Object(entry) => {
                let only = entry["only"].as_str();
                assert!(
                    matches!(only, Some("java" | "rust")),
                    "{fixture}: {name} needs \"only\": \"java\" or \"rust\""
                );
                assert!(
                    entry
                        .get("comment")
                        .and_then(Value::as_str)
                        .is_some_and(|c| !c.is_empty()),
                    "{fixture}: platform-specific {name} needs a comment"
                );
                if only != Some("rust") {
                    continue;
                }
                entry["availability"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{fixture}: {name} has no availability"))
            }
            _ => panic!("{fixture}: {name} is neither a string nor an object"),
        };
        expected.insert(name.clone(), availability.to_owned());
    }
    expected
}

#[test]
fn rust_capabilities_match_the_shared_contract() {
    let mut drift = Vec::new();
    for (fixture, xml, json) in CONTRACTS {
        let contract: Value =
            serde_json::from_str(json).unwrap_or_else(|e| panic!("{fixture}: {e}"));
        assert_eq!(
            contract["serverinfo"].as_str(),
            Some(fixture),
            "{fixture}: serverinfo field"
        );
        let mut caps = ServerInfo::parse(xml, 47989)
            .unwrap_or_else(|e| panic!("{fixture}: {e:?}"))
            .capabilities;
        if let Some(native) = contract.get("nativeCapabilities") {
            let native: NativeCapabilities = serde_json::from_value(native.clone())
                .unwrap_or_else(|e| panic!("{fixture}: nativeCapabilities: {e}"));
            caps = caps.with_native(&native);
        }
        if contract["family"].as_str() != Some(family_name(caps.family())) {
            drift.push(format!(
                "{fixture}: family {} != {}",
                family_name(caps.family()),
                contract["family"]
            ));
        }
        if contract["hostVersion"].as_str() != caps.host_version() {
            drift.push(format!(
                "{fixture}: hostVersion {:?} != {}",
                caps.host_version(),
                contract["hostVersion"]
            ));
        }
        let features = contract["features"]
            .as_object()
            .unwrap_or_else(|| panic!("{fixture}: no features object"));
        let mut expected = expected_for_rust(fixture, features);
        for (name, availability) in desktop_only(fixture) {
            let shared = expected.insert(name.into(), availability.into());
            assert!(
                shared.is_none(),
                "{fixture}: {name} is in the shared contract"
            );
        }
        for feature in Feature::ALL {
            let name = feature_name(feature);
            let actual = availability_name(caps.availability(feature));
            match expected.remove(name) {
                None => drift.push(format!("{fixture}: {name} is not in the contract")),
                Some(want) if want != actual => {
                    drift.push(format!("{fixture}: {name} {actual} != {want}"))
                }
                Some(_) => {}
            }
        }
        for name in expected.keys() {
            drift.push(format!(
                "{fixture}: {name} is in the contract but not in Feature::ALL"
            ));
        }
    }
    assert!(
        drift.is_empty(),
        "capabilities drift:\n{}",
        drift.join("\n")
    );
}

/// Every serverinfo fixture has a contract, and every contract is replayed here.
#[test]
fn every_serverinfo_fixture_has_a_contract() {
    let names = |dir: &str, suffix: &str| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{dir}: {e}"))
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter_map(|name| name.strip_suffix(suffix).map(str::to_owned))
            .collect();
        names.sort();
        names
    };
    let fixtures = names(PROTOCOL, "-serverinfo.xml");
    let contracts = names(&format!("{PROTOCOL}/capabilities"), "-serverinfo.json");
    let mut listed: Vec<String> = CONTRACTS
        .iter()
        .map(|(fixture, _, _)| fixture.strip_suffix("-serverinfo.xml").unwrap().to_owned())
        .collect();
    listed.sort();
    assert_eq!(
        fixtures, contracts,
        "a serverinfo fixture without a contract, or the reverse"
    );
    assert_eq!(
        fixtures, listed,
        "CONTRACTS must list every serverinfo fixture"
    );
}
