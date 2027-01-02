//! The JSON examples of `docs/native-api.md`, one fixture each. Nightjar's
//! tests read the same files.
use super::{fixture, round_trip};
use rubylight_native_api::capabilities::Capabilities;
use rubylight_native_api::error::{ErrorBody, ErrorCode};
use rubylight_native_api::files::{FileList, Uploaded};
use rubylight_native_api::folders::{EntryKind, FolderAccess, FolderEntries, FolderList};
use rubylight_native_api::library::{Library, UpdateReply, UpdateRequest, UpdateState};
use rubylight_native_api::pairing::{PairingApprove, PairingDeny, PairingRequests};
use rubylight_native_api::power::{Power, PowerRequest, Update};
use rubylight_native_api::radeon::{Change, ControlState, Kind, Radeon, SettingsWrite, Value};
use rubylight_native_api::session::{
    ActionId, LaunchStep, LauncherKind, Owner, ProfileState, Session, State,
};
use rubylight_native_api::{API_VERSION, PREFIX, SERVERINFO_FIELD, feature, folders, usb};
use serde_json::{Value as Json, json};

#[test]
fn constants_match_the_spec() {
    assert_eq!(API_VERSION, 1);
    assert_eq!(PREFIX, "/api/native/v1");
    assert_eq!(SERVERINFO_FIELD, "NativeApiVersion");
}

#[test]
fn capabilities_round_trip() {
    let capabilities: Capabilities = round_trip("capabilities");
    assert_eq!(capabilities.api_version, API_VERSION);
    assert!(capabilities.features.iter().any(|f| f == feature::LIBRARY));
    assert!(
        capabilities
            .features
            .iter()
            .any(|f| f == feature::CLOSE_GAME)
    );
    assert!(capabilities.permissions.launch && !capabilities.permissions.host_control);
    assert!(
        capabilities
            .features
            .iter()
            .any(|f| f == feature::FILES_UPLOAD)
    );
    assert!(capabilities.permissions.file_upload && !capabilities.permissions.file_download);
    assert!(!capabilities.permissions.usb && !capabilities.permissions.shared_folders);
    assert!(capabilities.host.os.is_none());
    assert!(capabilities.host.gpu.is_none());
    assert!(capabilities.host.gpu_driver.is_none());
    assert!(capabilities.host.git_commit.is_none());
}

#[test]
fn capabilities_host_diagnostics_fields_are_additive_and_optional() {
    let mut value: Json = serde_json::from_str(&fixture("capabilities")).unwrap();
    let host = value["host"].as_object_mut().unwrap();
    host.insert("os".into(), json!("Windows 11 24H2 (26100.3476)"));
    host.insert("gpu".into(), json!("AMD Radeon RX 9070 XT"));
    host.insert("gpu_driver".into(), json!("32.0.12033.1030"));
    host.insert("git_commit".into(), json!("abc1234"));
    let parsed: Capabilities = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        parsed.host.os.as_deref(),
        Some("Windows 11 24H2 (26100.3476)")
    );
    assert_eq!(parsed.host.gpu.as_deref(), Some("AMD Radeon RX 9070 XT"));
    assert_eq!(parsed.host.gpu_driver.as_deref(), Some("32.0.12033.1030"));
    assert_eq!(parsed.host.git_commit.as_deref(), Some("abc1234"));
    let round_tripped: Json = serde_json::to_value(&parsed).unwrap();
    assert_eq!(round_tripped, value);
}

#[test]
fn pairing_requests_round_trip_without_a_certificate_and_requests_stay_strict() {
    let requests: PairingRequests = round_trip("pairing_requests");
    assert_eq!(requests.requests[0].name, "Living room TV");
    assert!(!fixture("pairing_requests").contains("cert"));
    assert_eq!(feature::PAIRING_APPROVE, "pairing.approve");
    let approve: PairingApprove =
        serde_json::from_value(json!({"id": "a", "pin": "1234"})).unwrap();
    assert_eq!(approve.pin, "1234");
    assert!(
        serde_json::from_value::<PairingApprove>(json!({"id": "a", "pin": "1", "x": 1})).is_err()
    );
    assert!(serde_json::from_value::<PairingDeny>(json!({"id": "a", "x": 1})).is_err());
    assert_eq!(ErrorCode::WrongPin.status(), 422);
    assert_eq!(ErrorCode::PairingUnconfirmed.status(), 409);
    assert_eq!(ErrorCode::PairingEnded.status(), 409);
    assert_eq!(ErrorCode::PairingCooldown.status(), 409);
}

#[test]
fn a_host_before_3_0_grants_no_usb_or_folders() {
    let mut value: Json = serde_json::from_str(&fixture("capabilities")).unwrap();
    let permissions = value["permissions"].as_object_mut().unwrap();
    permissions.remove("usb");
    permissions.remove("shared_folders");
    let capabilities: Capabilities = serde_json::from_value(value).unwrap();
    assert!(!capabilities.permissions.usb && !capabilities.permissions.shared_folders);
}

#[test]
fn the_3_0_features_and_paths_keep_their_names() {
    assert_eq!(feature::USB, "usb");
    assert_eq!(feature::CLIPBOARD_IMAGE, "clipboard.image");
    assert_eq!(feature::FOLDERS, "folders");
    assert_eq!(feature::FOLDERS_MOUNT, "folders.mount");
    assert_eq!(usb::TUNNEL_PATH, "/usb/tunnel");
    assert_eq!(usb::UPGRADE, "rubylight-usbip/1");
    assert_eq!(usb::TOKEN_HEADER, "X-Rubylight-Usb-Token");
    assert_eq!(usb::TOKEN_BYTES, 16);
    assert_eq!(usb::TOKEN_TTL_SECS, 30);
    assert_eq!(folders::FOLDERS_PATH, "/folders");
    assert_eq!(folders::ENTRIES_PATH, "/entries");
    assert_eq!(folders::CONTENT_PATH, "/content");
    assert_eq!(folders::DAV_PATH, "/dav/");
}

#[test]
fn folders_round_trip() {
    let list: FolderList = round_trip("folders");
    assert_eq!(list.folders.len(), 2);
    assert_eq!(list.folders[0].access, FolderAccess::Read);
    assert_eq!(list.folders[1].access, FolderAccess::Write);
    let entries: FolderEntries = round_trip("folder_entries");
    assert_eq!(entries.entries[0].kind, EntryKind::Dir);
    assert_eq!(entries.entries[1].kind, EntryKind::File);
    assert_eq!(entries.entries[1].size, 1048576);
}

#[test]
fn a_host_before_file_transfer_grants_no_file_permissions() {
    let mut value: Json = serde_json::from_str(&fixture("capabilities")).unwrap();
    let permissions = value["permissions"].as_object_mut().unwrap();
    permissions.remove("file_upload");
    permissions.remove("file_download");
    let capabilities: Capabilities = serde_json::from_value(value).unwrap();
    assert!(!capabilities.permissions.file_upload && !capabilities.permissions.file_download);
}

#[test]
fn files_round_trip() {
    let list: FileList = round_trip("files");
    assert_eq!(list.files.len(), 2);
    assert_eq!(list.files[0].name, "clip (1).mp4");
    let uploaded: Uploaded =
        serde_json::from_value(json!({"name": "clip (1).mp4", "size": 52428800})).unwrap();
    assert_eq!(uploaded.size, list.files[0].size);
}

#[test]
fn library_round_trip_keeps_nulls_on_purpose() {
    let library: Library = round_trip("library");
    assert_eq!(library.games.len(), 2);
    let manual = &library.games[1];
    assert!(manual.game_id.is_none() && manual.store.is_none() && manual.installed.is_none());
    assert!(manual.running);
    assert_eq!(library.games[0].last_played, Some(1788025796));
    assert_eq!(manual.last_played, None, "absent: no store says");
    assert_eq!(library.games[0].playtime_minutes, Some(5412));
    assert_eq!(manual.playtime_minutes, None, "absent: no store says");
    assert_eq!(library.games[0].collections, ["Favorites", "VR"]);
    assert!(manual.collections.is_empty(), "absent: in none");
    let update = library.games[0].update.unwrap();
    assert_eq!(update.state, UpdateState::Updating);
    assert_eq!(update.bytes_done, Some(4_800_000_000));
    assert_eq!(manual.update, None, "absent: nothing to update");
    let text = serde_json::to_string(&library).unwrap();
    assert!(text.contains("\"game_id\":null"));
    assert!(text.contains("\"store\":null"));
    assert!(text.contains("\"installed\":null"));
}

#[test]
fn library_update_round_trips_and_the_request_stays_strict() {
    let reply: UpdateReply = round_trip("library_update");
    assert!(reply.asked);
    assert_eq!(reply.update.unwrap().state, UpdateState::Waiting);
    let idle: UpdateReply = serde_json::from_value(json!({"asked": false})).unwrap();
    assert_eq!(idle.update, None);
    assert!(serde_json::from_value::<UpdateRequest>(json!({"install_id": "a"})).is_ok());
    assert!(serde_json::from_value::<UpdateRequest>(json!({"install_id": "a", "x": 1})).is_err());
    assert_eq!(feature::LIBRARY_UPDATES, "library.updates");
}

#[test]
fn session_round_trip() {
    let session: Session = round_trip("session");
    assert_eq!(session.state, State::Suspended);
    assert_eq!(session.owner, Owner::You);
    assert_eq!(session.actions.len(), 4);
    assert_eq!(session.actions[1].id, ActionId::Disconnect);
    assert_eq!(session.actions[1].reason, Some(ErrorCode::NotStreaming));
    assert_eq!(
        session.actions[3].reason,
        Some(ErrorCode::HostControlRequired)
    );
}

#[test]
fn session_with_a_launcher_notice_and_a_radeon_profile_round_trips() {
    let session: Session = round_trip("session_launcher");
    let launcher = session.launcher.as_ref().unwrap();
    assert_eq!(launcher.launcher, "steam");
    assert_eq!(launcher.kind, LauncherKind::Update);
    let profile = session.radeon_profile.as_ref().unwrap();
    assert_eq!(profile.state, ProfileState::Applied);
    assert_eq!(
        profile.settings,
        ["frame_rate_target.enabled", "frame_rate_target.fps"]
    );
    // A host without either field is the plain session of before.
    let plain: Session = round_trip("session");
    assert!(plain.launcher.is_none() && plain.radeon_profile.is_none());
    let text = serde_json::to_string(&plain).unwrap();
    assert!(!text.contains("launcher") && !text.contains("radeon_profile"));
}

#[test]
fn a_session_says_what_its_launch_waits_for() {
    let session: Session = round_trip("session_launch_step");
    assert_eq!(session.launch_step, Some(LaunchStep::SteamAccount));
    let plain: Session = round_trip("session");
    assert_eq!(plain.launch_step, None);
    let text = serde_json::to_string(&plain).unwrap();
    assert!(!text.contains("launch_step"));
}

#[test]
fn a_kind_or_state_from_a_newer_host_decodes_as_unknown() {
    let session: Session = serde_json::from_value(json!({
        "revision": 1, "state": "streaming", "owner": "you", "app": null,
        "game_running": true, "actions": [],
        "launcher": { "launcher": "gog", "kind": "region_lock", "window_title": "x", "since_unix_ms": 1 },
        "launch_step": "shader_cache",
        "radeon_profile": { "profile": "quality", "state": "queued" }
    }))
    .unwrap();
    assert_eq!(session.launcher.unwrap().kind, LauncherKind::Unknown);
    assert_eq!(session.radeon_profile.unwrap().state, ProfileState::Unknown);
    assert_eq!(session.launch_step, Some(LaunchStep::Unknown));
}

#[test]
fn session_without_details_serialises_null_app_and_no_times() {
    let session = Session {
        revision: 3,
        state: State::Streaming,
        owner: Owner::OtherDevice,
        app: None,
        game_running: true,
        since_unix_ms: None,
        suspended_until_unix_ms: None,
        launcher: None,
        launch_step: None,
        radeon_profile: None,
        microphone_busy: false,
        playing_on: None,
        moved_to: None,
        owns_game: false,
        press_failed: false,
        actions: vec![],
    };
    let value = serde_json::to_value(&session).unwrap();
    assert_eq!(value["app"], Json::Null);
    assert!(value.get("since_unix_ms").is_none());
    assert!(value.get("suspended_until_unix_ms").is_none());
    assert_eq!(value["owner"], "other_device");
}

#[test]
fn radeon_round_trip() {
    let radeon: Radeon = round_trip("radeon");
    let settings = &radeon.gpus[0].settings;
    assert_eq!(settings.len(), 5);
    assert_eq!(settings[0].value, Some(Value::Bool(true)));
    assert_eq!(settings[1].value, Some(Value::Integer(144)));
    assert_eq!(settings[1].kind, Kind::Integer);
    let restore = settings[1].restore.as_ref().unwrap();
    assert_eq!(restore.original, Value::Integer(120));
    assert_eq!(settings[2].state, ControlState::NeedsExternalSetup);
    assert_eq!(settings[3].state, ControlState::Unsupported);
    assert!(settings[3].value.is_none());
    assert_eq!(settings[4].state, ControlState::TemporarilyUnavailable);
}

#[test]
fn settings_write_round_trip() {
    let write: SettingsWrite = round_trip("settings_write");
    assert_eq!(write.gpu, 11520);
    assert_eq!(
        write.changes,
        vec![
            Change {
                id: "chill.enabled".into(),
                value: Value::Bool(true)
            },
            Change {
                id: "chill.max_fps".into(),
                value: Value::Integer(144)
            },
        ]
    );
}

#[test]
fn error_round_trip_and_status_table() {
    let body: ErrorBody = round_trip("error");
    assert_eq!(body.error.code, ErrorCode::HostControlRequired);
    let table = [
        (ErrorCode::NotPaired, 403),
        (ErrorCode::PermissionRequired, 403),
        (ErrorCode::HostControlRequired, 403),
        (ErrorCode::NotFound, 404),
        (ErrorCode::InvalidRequest, 400),
        (ErrorCode::InvalidValue, 422),
        (ErrorCode::NotWritable, 422),
        (ErrorCode::NoSession, 409),
        (ErrorCode::NotSessionOwner, 409),
        (ErrorCode::SessionBusy, 409),
        (ErrorCode::DriverRejected, 409),
        (ErrorCode::TemporarilyUnavailable, 503),
        (ErrorCode::Internal, 500),
        (ErrorCode::Forbidden, 403),
        (ErrorCode::FileTransferDisabled, 403),
        (ErrorCode::InvalidName, 400),
        (ErrorCode::IncompleteUpload, 400),
        (ErrorCode::LengthRequired, 411),
        (ErrorCode::TooLarge, 413),
        (ErrorCode::InsufficientStorage, 507),
        (ErrorCode::NoConsoleUser, 409),
        (ErrorCode::TransferBusy, 409),
        (ErrorCode::UsbDisabled, 403),
        (ErrorCode::UsbLimit, 409),
        (ErrorCode::FoldersDisabled, 403),
        (ErrorCode::FolderUnreadable, 403),
        (ErrorCode::CoopRefused, 409),
    ];
    for (code, status) in table {
        assert_eq!(code.status(), status, "{code:?}");
    }
}

#[test]
fn every_error_code_has_its_snake_case_name() {
    for (code, name) in [
        (ErrorCode::NotPaired, "not_paired"),
        (ErrorCode::PermissionRequired, "permission_required"),
        (ErrorCode::HostControlRequired, "host_control_required"),
        (ErrorCode::NotFound, "not_found"),
        (ErrorCode::InvalidRequest, "invalid_request"),
        (ErrorCode::InvalidValue, "invalid_value"),
        (ErrorCode::NotWritable, "not_writable"),
        (ErrorCode::NoSession, "no_session"),
        (ErrorCode::NotSessionOwner, "not_session_owner"),
        (ErrorCode::SessionBusy, "session_busy"),
        (ErrorCode::DriverRejected, "driver_rejected"),
        (ErrorCode::TemporarilyUnavailable, "temporarily_unavailable"),
        (ErrorCode::Internal, "internal"),
        (ErrorCode::NotStreaming, "not_streaming"),
        (ErrorCode::Forbidden, "forbidden"),
        (ErrorCode::FileTransferDisabled, "file_transfer_disabled"),
        (ErrorCode::InvalidName, "invalid_name"),
        (ErrorCode::IncompleteUpload, "incomplete_upload"),
        (ErrorCode::LengthRequired, "length_required"),
        (ErrorCode::TooLarge, "too_large"),
        (ErrorCode::InsufficientStorage, "insufficient_storage"),
        (ErrorCode::NoConsoleUser, "no_console_user"),
        (ErrorCode::TransferBusy, "transfer_busy"),
        (ErrorCode::UsbDisabled, "usb_disabled"),
        (ErrorCode::UsbLimit, "usb_limit"),
        (ErrorCode::FoldersDisabled, "folders_disabled"),
        (ErrorCode::FolderUnreadable, "folder_unreadable"),
        (ErrorCode::CoopRefused, "coop_refused"),
    ] {
        assert_eq!(serde_json::to_value(code).unwrap(), name);
        assert_eq!(
            serde_json::from_value::<ErrorCode>(json!(name)).unwrap(),
            code
        );
    }
}

#[test]
fn unknown_enum_values_decode_to_unknown() {
    let code: ErrorCode = serde_json::from_value(json!("quota_exceeded")).unwrap();
    assert_eq!(code, ErrorCode::Unknown);
    assert_eq!(
        serde_json::from_value::<State>(json!("hibernating")).unwrap(),
        State::Unknown
    );
    assert_eq!(
        serde_json::from_value::<Owner>(json!("team")).unwrap(),
        Owner::Unknown
    );
    assert_eq!(
        serde_json::from_value::<ActionId>(json!("reboot")).unwrap(),
        ActionId::Unknown
    );
    assert_eq!(
        serde_json::from_value::<ControlState>(json!("beta")).unwrap(),
        ControlState::Unknown
    );
    assert_eq!(
        serde_json::from_value::<Kind>(json!("slider")).unwrap(),
        Kind::Unknown
    );
    assert_eq!(
        serde_json::from_value::<FolderAccess>(json!("append")).unwrap(),
        FolderAccess::Unknown
    );
    assert_eq!(
        serde_json::from_value::<EntryKind>(json!("link")).unwrap(),
        EntryKind::Unknown
    );
}

#[test]
fn unknown_values_inside_a_response_do_not_fail_it() {
    let mut value: Json = serde_json::from_str(&fixture("session")).unwrap();
    value["state"] = json!("hibernating");
    value["actions"][0]["id"] = json!("reboot");
    value["actions"][1]["reason"] = json!("quota_exceeded");
    let session: Session = serde_json::from_value(value).unwrap();
    assert_eq!(session.state, State::Unknown);
    assert_eq!(session.actions[0].id, ActionId::Unknown);
    assert_eq!(session.actions[1].reason, Some(ErrorCode::Unknown));
}

#[test]
fn responses_ignore_unknown_fields() {
    let mut value: Json = serde_json::from_str(&fixture("library")).unwrap();
    value["next_page"] = json!("later");
    value["games"][0]["artwork"]["hero"] = json!("/appasset?appid=1&AssetType=3");
    value["games"][0]["artwork"]["future_slot"] = json!("/appasset?appid=1&AssetType=99");
    let library: Library = serde_json::from_value(value).unwrap();
    assert_eq!(library.games.len(), 2);
    assert_eq!(
        library.games[0].artwork.hero.as_deref(),
        Some("/appasset?appid=1&AssetType=3")
    );

    let mut value: Json = serde_json::from_str(&fixture("radeon")).unwrap();
    value["gpus"][0]["settings"][0]["tooltip"] = json!("new");
    serde_json::from_value::<Radeon>(value).unwrap();
}

#[test]
fn unknown_value_shapes_do_not_fail_a_radeon_response() {
    let mut value: Json = serde_json::from_str(&fixture("radeon")).unwrap();
    let settings = &mut value["gpus"][0]["settings"];
    settings[0]["value"] = json!(0.75);
    settings[1]["value"] = json!([144, 60]);
    settings[1]["range"] = json!({ "min": 0.5, "max": 1.5, "step": 0.25 });
    settings[1]["restore"] = json!({ "original": [120], "written": { "fps": 144 } });
    let radeon: Radeon = serde_json::from_value(value).unwrap();
    let settings = &radeon.gpus[0].settings;
    assert_eq!(settings.len(), 5);
    assert_eq!(settings[0].value, None);
    assert_eq!(settings[0].state, ControlState::Configurable);
    assert_eq!(settings[1].value, None);
    assert_eq!(settings[1].range, None);
    assert_eq!(settings[1].restore, None);
    // The settings next to it still read as before.
    assert_eq!(settings[2].value, Some(Value::Bool(false)));
    // A null stays absent too.
    let setting: rubylight_native_api::radeon::Setting = serde_json::from_value(json!({
        "id": "x.y", "group": "x", "kind": "toggle", "state": "configurable", "value": null
    }))
    .unwrap();
    assert_eq!(setting.value, None);
}

#[test]
fn requests_stay_strict_about_value_shapes() {
    for value in [json!(1.5), json!([1]), json!({ "a": 1 }), json!(null)] {
        let body = json!({ "gpu": 1, "changes": [{ "id": "x.y", "value": value }] });
        assert!(
            serde_json::from_value::<SettingsWrite>(body).is_err(),
            "{value}"
        );
    }
}

#[test]
fn requests_reject_unknown_fields() {
    let mut value: Json = serde_json::from_str(&fixture("settings_write")).unwrap();
    value["dry_run"] = json!(true);
    let error = serde_json::from_value::<SettingsWrite>(value).unwrap_err();
    assert!(error.to_string().contains("dry_run"), "{error}");

    let mut value: Json = serde_json::from_str(&fixture("settings_write")).unwrap();
    value["changes"][0]["unit"] = json!("fps");
    let error = serde_json::from_value::<SettingsWrite>(value).unwrap_err();
    assert!(error.to_string().contains("unit"), "{error}");
}

#[test]
fn requests_reject_malformed_bodies() {
    for body in [
        json!({}),
        json!({"gpu": "11520", "changes": []}),
        json!({"gpu": 1, "changes": [{"id": "x"}]}),
        json!({"gpu": 1, "changes": [{"id": "x", "value": 1.5}]}),
        json!({"gpu": 1, "changes": [{"id": "x", "value": null}]}),
    ] {
        assert!(
            serde_json::from_value::<SettingsWrite>(body.clone()).is_err(),
            "{body}"
        );
    }
}

#[test]
fn setting_values_pick_their_variant() {
    assert_eq!(
        serde_json::from_value::<Value>(json!(false)).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        serde_json::from_value::<Value>(json!(-3)).unwrap(),
        Value::Integer(-3)
    );
    assert_eq!(
        serde_json::from_value::<Value>(json!("balanced")).unwrap(),
        Value::Choice("balanced".into())
    );
}

#[test]
fn choice_settings_carry_options() {
    let setting: rubylight_native_api::radeon::Setting = serde_json::from_value(json!({
        "id": "vsync.mode", "group": "vsync", "kind": "choice", "state": "configurable",
        "value": "off",
        "options": [{"value": "off", "label": "Off"}, {"value": "on", "label": "Always on"}]
    }))
    .unwrap();
    assert_eq!(setting.options.len(), 2);
    assert_eq!(setting.value, Some(Value::Choice("off".into())));
    let without: rubylight_native_api::radeon::Setting = serde_json::from_value(json!({
        "id": "rsr.enabled", "group": "rsr", "kind": "toggle", "state": "unsupported"
    }))
    .unwrap();
    assert!(without.options.is_empty());
    assert!(
        serde_json::to_value(&without)
            .unwrap()
            .get("options")
            .is_none()
    );
}

#[test]
fn power_and_update_round_trip() {
    let power: Power = round_trip("power");
    assert!(!power.restart.available && power.token.is_none());
    assert_eq!(power.restart, power.shutdown);
    let update: Update = round_trip("update");
    assert_eq!(update.latest_version.as_deref(), Some("v3.4.0"));
    assert_eq!(
        update.waiting_for.as_deref(),
        Some("Living room TV is streaming from this PC.")
    );
    // An older host leaves it out.
    let mut older = serde_json::to_value(&update).unwrap();
    assert!(update.install_now);
    older.as_object_mut().unwrap().remove("waiting_for");
    older.as_object_mut().unwrap().remove("install_now");
    let older: Update = serde_json::from_value(older).unwrap();
    assert_eq!(older.waiting_for, None);
    assert!(!older.install_now);
    // A request carries the token and nothing else.
    assert!(serde_json::from_value::<PowerRequest>(json!({"token": "ab", "force": true})).is_err());
    assert_eq!(
        (
            feature::POWER_RESTART,
            feature::POWER_SHUTDOWN,
            feature::UPDATE
        ),
        ("power.restart", "power.shutdown", "update")
    );
    let refused: ErrorCode = serde_json::from_value(json!("host_in_use")).unwrap();
    assert_eq!((refused, refused.status()), (ErrorCode::HostInUse, 409));
    assert_eq!(ErrorCode::TokenExpired.status(), 409);
    assert_eq!(ErrorCode::UpdateUnavailable.status(), 409);
}

#[test]
fn quick_suspend_round_trips() {
    use rubylight_native_api::quick_suspend::{QuickSuspendStatus, SuspendState};
    let status: QuickSuspendStatus = round_trip("quick_suspend");
    assert_eq!(status.state, SuspendState::Suspended);
    assert_eq!(status.suspended_count, 2);
    let refused: QuickSuspendStatus = round_trip("quick_suspend_refused");
    assert_eq!(refused.state, SuspendState::Refused);
    // The stable names are the control message's (0x554B, `Reason::as_str`).
    assert_eq!(refused.reason, "anti_cheat_detected");
    assert_eq!(refused.anti_cheat.as_deref(), Some("Easy Anti-Cheat"));
    assert_eq!(status.anti_cheat, None);
    assert_eq!(feature::QUICK_SUSPEND, "session.quick_suspend");
}

#[test]
fn stream_doctor_round_trips() {
    use rubylight_native_api::doctor::{
        DoctorSnapshot, HostProblem, HostStage, RemedyId, WINDOW_SECONDS,
    };
    let snapshot: DoctorSnapshot = round_trip("stream_doctor");
    assert_eq!(snapshot.window_seconds, WINDOW_SECONDS);
    let stages = snapshot.host_stages.expect("stages");
    assert_eq!(stages.dominant_stage, Some(HostStage::Encode));
    assert_eq!(stages.lost_us.encode, 642_500);
    let trial = &snapshot.active_trials[0];
    assert_eq!(
        (trial.remedy, trial.applied_value, trial.previous_value),
        (RemedyId::BitrateStepdown, 36_000, 45_000)
    );
    assert_eq!(
        snapshot.eligible_remedies[0].reason.as_deref(),
        Some("trial_active")
    );
    assert_eq!(snapshot.problems, [HostProblem::SoundUnavailable]);
    assert_eq!(feature::STREAM_DOCTOR_V2, "stream.doctor_v2");
}

#[test]
fn hub_snapshot_round_trips_and_profile_write_stays_strict() {
    use rubylight_native_api::hub::{
        HubSnapshot, ProfileDeleteResult, ProfileScope, ProfileWrite, SNAPSHOT_SCHEMA_VERSION,
        StreamProfileSpec,
    };
    let snapshot: HubSnapshot = round_trip("hub_snapshot");
    assert_eq!(snapshot.schema_version, SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(snapshot.snapshot_revision, 42);
    assert_eq!(snapshot.profiles[0].stream.resolution_scale_pct, Some(85));
    assert_eq!(
        snapshot.profiles[0]
            .stream
            .display_matcher
            .as_ref()
            .map(|m| m.id.as_str()),
        Some("edid:BOE08A1")
    );
    assert_eq!(feature::HUB_SYNC, "hub.sync");
    assert_eq!(ErrorCode::RevisionConflict.status(), 409);

    // Unknown fields and newer scopes on responses stay forward-compatible.
    let newer: HubSnapshot = serde_json::from_value(json!({
        "schema_version": 2,
        "snapshot_revision": 99,
        "future_field": true,
        "profiles": [{ "id": "p", "scope": "team", "name": "Test" }]
    }))
    .unwrap();
    assert_eq!(newer.profiles[0].scope, ProfileScope::Unknown);
    // Client commands are not part of a host's stream profiles and are dropped on the way in.
    let hostile: HubSnapshot = serde_json::from_value(json!({
        "profiles": [{
            "id": "p",
            "stream": {
                "fps": 60,
                "client_command_start": "calc.exe",
                "client_command_end": "calc.exe"
            }
        }]
    }))
    .unwrap();
    assert_eq!(hostile.profiles[0].stream.fps, Some(60));
    assert!(
        !serde_json::to_string(&hostile)
            .unwrap()
            .contains("calc.exe")
    );

    // Legacy "sgsr2" reads back as "sgsr1".
    let legacy: StreamProfileSpec = serde_json::from_str(r#"{"upscaling":"sgsr2"}"#).unwrap();
    assert_eq!(legacy.upscaling.as_deref(), Some("sgsr1"));

    // Write request rejects unknown fields loudly.
    assert!(
        serde_json::from_value::<ProfileWrite>(json!({
            "scope": "device",
            "name": "OK"
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<ProfileWrite>(json!({
            "scope": "device",
            "name": "Bad",
            "extra_typo": true
        }))
        .is_err()
    );

    let deleted: ProfileDeleteResult =
        serde_json::from_str(r#"{"deleted":true,"snapshot_revision":43}"#).unwrap();
    assert!(deleted.deleted && deleted.snapshot_revision == 43);
}

#[test]
fn monitor_switch_round_trips_and_request_stays_strict() {
    use rubylight_native_api::monitor_switch::{StreamDisplaysResponse, SwitchDisplayRequest};
    let response: StreamDisplaysResponse = round_trip("monitor_switch");
    assert!(response.eligible);
    assert_eq!(response.displays.len(), 2);
    assert_eq!(feature::MONITOR_SWITCH, "session.monitor_switch");
    assert_eq!(feature::PRIVACY_CURTAIN, "session.privacy_curtain");
    assert_eq!(feature::DVR_DOWNLOAD, "stream.dvr.download");

    // Capabilities decodes omitted, blank-only, full, and forward-compatible privacy curtain modes.
    let legacy_caps: Capabilities = round_trip("capabilities");
    assert_eq!(legacy_caps.privacy_curtain_modes, None);
    let mac_caps: Capabilities = serde_json::from_str(
        r#"{"api_version":1,"host":{"name":"Mac","version":"8.3.0","unique_id":"m"},"features":["library"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false},"privacy_curtain_modes":["blank","future"]}"#,
    )
    .unwrap();
    assert_eq!(
        mac_caps.privacy_curtain_modes,
        Some(vec![
            rubylight_native_api::privacy_curtain::PrivacyCurtainMode::Blank,
            rubylight_native_api::privacy_curtain::PrivacyCurtainMode::Unknown,
        ])
    );

    let req: SwitchDisplayRequest =
        serde_json::from_value(json!({"name": r"\\.\DISPLAY2"})).unwrap();
    assert_eq!(req.name, r"\\.\DISPLAY2");
    assert!(
        serde_json::from_value::<SwitchDisplayRequest>(
            json!({"name": r"\\.\DISPLAY2", "index": 2})
        )
        .is_err()
    );
}

#[test]
fn launch_monitors_round_trip() {
    use rubylight_native_api::launch_monitor::{LAUNCH_OPTION, LaunchDisplay, LaunchMonitors};
    let list: LaunchMonitors = round_trip("launch_monitors");
    assert_eq!(list.monitors.len(), 2);
    assert!(list.monitors[0].primary && !list.monitors[1].primary);
    assert_eq!(list.display_of(1), LaunchDisplay::Monitor);
    assert_eq!(list.display_of(881448767), LaunchDisplay::Virtual);
    assert_eq!(list.display_of(1719351212), LaunchDisplay::Fixed);
    assert_eq!(feature::LAUNCH_MONITOR, "session.launch_monitor");
    assert_eq!(LAUNCH_OPTION, "rlLaunchMonitor");
}

#[test]
fn frame_generation_round_trips() {
    use rubylight_native_api::frame_generation::{FrameGenerationState, FrameGenerationStatus};
    let status: FrameGenerationStatus = round_trip("frame_generation");
    assert_eq!(status.state, FrameGenerationState::On);
    assert_eq!(feature::FRAME_GENERATION, "session.frame_generation");
}

#[test]
fn workstation_agent_round_trips_and_action_request_stays_strict() {
    use rubylight_native_api::workstation_agent::{
        WorkstationAgentAction, WorkstationAgentActionRequest, WorkstationAgentState,
        WorkstationAgentStatus,
    };
    let status: WorkstationAgentStatus = round_trip("workstation_agent");
    assert!(status.available);
    assert_eq!(status.state, WorkstationAgentState::Active);
    assert!(status.active && !status.paused && !status.awaiting_approval && !status.killed);
    assert_eq!(status.control_session_id.as_deref(), Some("spectator-1"));
    assert_eq!(status.pending_request_id, None);
    assert_eq!(status.agent_name.as_deref(), Some("MCP Computer Use"));
    assert_eq!(status.audit_tail.len(), 2);
    assert_eq!(feature::WORKSTATION_AGENT, "workstation_agent");

    let mut awaiting_json: Json = serde_json::from_str(&fixture("workstation_agent")).unwrap();
    awaiting_json["state"] = json!("awaiting_approval");
    awaiting_json["active"] = json!(false);
    awaiting_json["awaiting_approval"] = json!(true);
    awaiting_json["pending_request_id"] = json!("req-7");
    let awaiting_status: WorkstationAgentStatus =
        serde_json::from_value(awaiting_json.clone()).unwrap();
    assert_eq!(awaiting_status.pending_request_id.as_deref(), Some("req-7"));
    assert_eq!(
        serde_json::to_value(&awaiting_status).unwrap(),
        awaiting_json
    );

    let req: WorkstationAgentActionRequest =
        serde_json::from_value(json!({"action": "takeover"})).unwrap();
    assert_eq!(req.action, WorkstationAgentAction::Takeover);
    assert_eq!(req.request_id, None);
    assert_eq!(
        serde_json::to_value(&req).unwrap(),
        json!({"action": "takeover"})
    );

    let approve_req: WorkstationAgentActionRequest =
        serde_json::from_value(json!({"action": "approve", "request_id": "req-7"})).unwrap();
    assert_eq!(approve_req.action, WorkstationAgentAction::Approve);
    assert_eq!(approve_req.request_id.as_deref(), Some("req-7"));
    assert_eq!(
        serde_json::to_value(&approve_req).unwrap(),
        json!({"action": "approve", "request_id": "req-7"})
    );

    assert!(
        serde_json::from_value::<WorkstationAgentActionRequest>(
            json!({"action": "takeover", "extra": true})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<WorkstationAgentActionRequest>(
            json!({"action": "approve", "request_id": "req-7", "extra": true})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<WorkstationAgentActionRequest>(json!({"action": "unknown"}))
            .is_err()
    );

    let mut newer: Json = serde_json::from_str(&fixture("workstation_agent")).unwrap();
    newer["state"] = json!("sandboxed");
    newer["future_flag"] = json!(true);
    let parsed: WorkstationAgentStatus = serde_json::from_value(newer).unwrap();
    assert_eq!(parsed.state, WorkstationAgentState::Unknown);
}
