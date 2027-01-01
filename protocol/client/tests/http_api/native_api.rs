//! The Rubylight native API v1 against `rubylight-native-api`'s JSON fixtures and
//! `HostClient` talking to a mock HTTPS host that checks the pinned certificate, the client
//! certificate, the paths and the POST content type. Hosts without the field are covered at the
//! parse layer in `gamestream/serverinfo.rs`.
use super::{
    MockHost, Reply, ServerOptions, client_identity, host_identity, other_host_identity,
    paired_client, serve_tls,
};
use nightjar_core::http::native_api::audio::{Audio, AudioWrite};
use nightjar_core::http::native_api::capabilities::Capabilities;
use nightjar_core::http::native_api::error::{ApiError, ErrorBody, ErrorCode};
use nightjar_core::http::native_api::frame_generation::FrameGenerationStatus;
use nightjar_core::http::native_api::library::Library;
use nightjar_core::http::native_api::monitor_switch::StreamDisplaysResponse;
use nightjar_core::http::native_api::party_audio::PartyAudioState;
use nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus;
use nightjar_core::http::native_api::radeon::{Radeon, SettingsWrite};
use nightjar_core::http::native_api::session::{
    ActionId, CouchMenu, CouchMenuRequest, Owner, Session, SessionApp, State,
};
use nightjar_core::http::native_api::wake::{AdapterKind, TargetState, Wake};
use nightjar_core::http::{ClientIdentity, Error, HostClient, LaunchRequest, ServerInfo};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../native-api/tests/fixtures");
const NAMES: [&str; 47] = [
    "auto_rate_check",
    "capabilities",
    "library",
    "library_update",
    "session",
    "session_launcher",
    "session_launch_step",
    "radeon",
    "settings_write",
    "error",
    "error_explained",
    "wake",
    "wake_relay",
    "wake_relay_enrolled",
    "audio",
    "audio_write",
    "files",
    "folder_entries",
    "folders",
    "frame_generation",
    "pairing_requests",
    "power",
    "update",
    "usb_attach",
    "usb_attach_answer",
    "usb_setup",
    "quick_suspend",
    "quick_suspend_refused",
    "dvr",
    "dvr_record",
    "dvr_clips",
    "stream_doctor",
    "hub_snapshot",
    "party_audio",
    "privacy_curtain",
    "monitor_switch",
    "launch_monitors",
    "workstation_agent",
    "workstation_apps",
    "workstation_browser",
    "workstation_displays",
    "workstation_manage",
    "workstation_session_refused",
    "workstation_session_ticket",
    "workstation_status",
    "workstation_viewers",
    "workstation_workspaces",
];

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{FIXTURES}/{name}.json")).unwrap()
}

/// Parses a fixture and writes it back: a field the types drop or rename fails here.
fn round_trip<T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug>(name: &str) -> T {
    let text = fixture(name);
    let typed: T = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        serde_json::to_value(&typed).unwrap(),
        serde_json::from_str::<Value>(&text).unwrap(),
        "{name}"
    );
    typed
}

#[test]
fn the_hosts_fixtures_parse_and_write_back() {
    let _: rubylight_native_api::auto_rate_check::Offer = round_trip("auto_rate_check");
    let capabilities: Capabilities = round_trip("capabilities");
    assert_eq!(capabilities.api_version, 1);
    assert!(capabilities.permissions.launch && !capabilities.permissions.host_control);
    let library: Library = round_trip("library");
    assert_eq!(library.games.len(), 2);
    assert!(library.games[1].running && library.games[1].game_id.is_none());
    let _: nightjar_core::http::native_api::library::UpdateReply = round_trip("library_update");
    let session: Session = round_trip("session");
    assert_eq!(
        (session.state, session.owner),
        (State::Suspended, Owner::You)
    );
    assert_eq!(session.actions.len(), 4);
    let _: Session = round_trip("session_launch_step");
    let radeon: Radeon = round_trip("radeon");
    assert!(radeon.host_control && radeon.writable_now);
    let write: SettingsWrite = round_trip("settings_write");
    assert_eq!((write.gpu, write.changes.len()), (11520, 2));
    let error: ErrorBody = round_trip("error");
    assert_eq!(error.error.code, ErrorCode::HostControlRequired);
    let explained: ErrorBody = round_trip("error_explained");
    assert_eq!(explained.error.code, ErrorCode::DriverRejected);
    assert!(explained.error.title.is_some() && explained.error.technical_detail.is_some());
    let wake: Wake = round_trip("wake");
    assert_eq!(wake.primary.as_deref(), Some("02:3C:5A:B7:2D:6E"));
    assert_eq!(
        (wake.targets[0].kind, wake.targets[0].state),
        (AdapterKind::Ethernet, TargetState::Ready)
    );
    assert_eq!(wake.targets[0].broadcasts, ["192.168.6.255"]);
    let usb: nightjar_core::http::native_api::usb::UsbSetup = round_trip("usb_setup");
    assert!(usb.error.is_some());
    let _: rubylight_native_api::usb::UsbAttach = round_trip("usb_attach");
    let _: rubylight_native_api::usb::UsbAttachAnswer = round_trip("usb_attach_answer");
    let _: Audio = round_trip("audio");
    let _: AudioWrite = round_trip("audio_write");
    let _: PartyAudioState = round_trip("party_audio");
    let _: PrivacyCurtainStatus = round_trip("privacy_curtain");
    let _: FrameGenerationStatus = round_trip("frame_generation");
    let _: StreamDisplaysResponse = round_trip("monitor_switch");
    let _: nightjar_core::http::native_api::launch_monitor::LaunchMonitors =
        round_trip("launch_monitors");
    let _: nightjar_core::http::native_api::workstation_agent::WorkstationAgentStatus =
        round_trip("workstation_agent");
    let _: nightjar_core::http::native_api::workstation_workspaces::Response =
        round_trip("workstation_workspaces");
    let _: nightjar_core::http::native_api::workstation::Status = round_trip("workstation_status");
    let _: nightjar_core::http::native_api::workstation::SessionReply =
        round_trip("workstation_session_ticket");
    let _: nightjar_core::http::native_api::workstation::SessionReply =
        round_trip("workstation_session_refused");
    let _: nightjar_core::http::native_api::workstation::Viewers =
        round_trip("workstation_viewers");
    let _: nightjar_core::http::native_api::workstation::Displays =
        round_trip("workstation_displays");
    let _: nightjar_core::http::native_api::workstation::Apps = round_trip("workstation_apps");
    let _: nightjar_core::http::native_api::workstation::Manage = round_trip("workstation_manage");
    let _: nightjar_core::http::native_api::workstation::Browser =
        round_trip("workstation_browser");
}

/// Every JSON fixture in `rubylight-native-api/tests/fixtures` is listed in `NAMES` and readable.
#[test]
fn the_fixture_list_matches_the_native_api_fixtures_directory() {
    let on_disk: BTreeSet<String> = std::fs::read_dir(FIXTURES)
        .unwrap_or_else(|e| panic!("{FIXTURES}: {e}"))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .collect();
    let listed: BTreeSet<String> = NAMES.iter().map(|&name| name.to_owned()).collect();
    assert_eq!(listed.len(), NAMES.len(), "NAMES contains duplicates");
    assert_eq!(on_disk, listed, "NAMES drifted from {FIXTURES}");
    for name in NAMES {
        let text = fixture(name);
        assert!(!text.is_empty(), "{name}.json must not be empty");
    }
}

// ---------------------------------------------------------------------------------------
// A mock HTTPS host.

/// Serves `handler(method, path, body) -> (status, body)` over TLS, asking for a client certificate.
fn serve(handler: impl Fn(&str, &str, &[u8]) -> (u16, String) + Send + 'static) -> MockHost {
    serve_as(host_identity(), handler)
}

/// [`serve`] with the TLS certificate of `identity`.
fn serve_as(
    identity: &ClientIdentity,
    handler: impl Fn(&str, &str, &[u8]) -> (u16, String) + Send + 'static,
) -> MockHost {
    serve_tls(
        identity,
        ServerOptions {
            mandatory_client_cert: false,
            read_body: true,
            ignore_write_errors: false,
        },
        move |method, path, body| {
            let (status, reply) = handler(method, path, body);
            Reply {
                status,
                content_type: "application/json; charset=utf-8",
                cache_control: Some("no-store"),
                body: reply.into_bytes(),
            }
        },
    )
}

fn error_body(code: ErrorCode, message: &str) -> String {
    serde_json::to_string(&ErrorBody {
        error: ApiError::new(code, message),
    })
    .unwrap()
}

/// A library of 3,000 games is sent once while it stays the same.
#[test]
fn an_unchanged_library_is_not_sent_again() {
    let games: Vec<_> = (0..3000)
        .map(|at| {
            json!({"install_id": format!("game-{at}"), "app_id": at + 1, "title": format!("Game {at}"),
                   "running": false, "artwork": {"version": ""}})
        })
        .collect();
    let body = json!({"revision": "r1", "games": games}).to_string();
    let answers = std::sync::atomic::AtomicUsize::new(0);
    let host = serve_tls(
        host_identity(),
        ServerOptions {
            mandatory_client_cert: false,
            read_body: true,
            ignore_write_errors: false,
        },
        move |_, _, _| {
            let held = answers.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1;
            Reply {
                status: if held { 304 } else { 200 },
                content_type: "application/json; charset=utf-8",
                cache_control: Some("no-store\r\nETag: \"one\""),
                body: if held {
                    Vec::new()
                } else {
                    body.clone().into_bytes()
                },
            }
        },
    );
    let client = paired_client(&host);
    let first = client.library().unwrap();
    assert_eq!(first.library.games.len(), 3000);
    assert_eq!(client.library().unwrap(), first);
    // Another list than the one that is held is asked for in full.
    client.library_with_unadded(true).unwrap();
    let seen = host.seen.lock().unwrap();
    let asked: Vec<bool> = seen
        .iter()
        .map(|request| request.head.contains("If-None-Match: \"one\"\r\n"))
        .collect();
    assert_eq!(asked, [false, true, false]);
}

#[test]
fn every_call_reaches_its_path_with_the_certificate_and_the_content_type() {
    let idle_session = json!({
        "revision": 43,
        "state": "idle",
        "owner": "none",
        "app": null,
        "game_running": false,
        "actions": []
    })
    .to_string();
    let host = serve(move |method, path, _| match (method, path) {
        ("GET", "/api/native/v1/capabilities") => (200, fixture("capabilities")),
        ("GET", "/api/native/v1/library") => (200, fixture("library")),
        ("GET", "/api/native/v1/session") => (200, fixture("session")),
        (
            "POST",
            "/api/native/v1/session/disconnect"
            | "/api/native/v1/session/end"
            | "/api/native/v1/session/close-game",
        ) => (200, idle_session.clone()),
        ("GET", "/api/native/v1/radeon")
        | ("POST", "/api/native/v1/radeon/settings" | "/api/native/v1/radeon/restore") => {
            (200, fixture("radeon"))
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);

    let capabilities = client.native_capabilities().unwrap();
    assert_eq!(
        capabilities.features,
        [
            "library",
            "session",
            "session.close_game",
            "radeon.read",
            "radeon.write",
            "files.upload",
            "files.download"
        ]
    );
    assert_eq!(client.library().unwrap().library.games[0].title, "Dota 2");
    let session = client.session().unwrap();
    assert_eq!(
        (session.state, session.owner),
        (State::Suspended, Owner::You)
    );
    assert_eq!(
        session.app,
        Some(SessionApp {
            install_id: "c6f1a9a4-4b51-5f43-9d0b-7a2b1c2d3e4f".into(),
            app_id: 1093052211,
            title: "Dota 2".into()
        })
    );
    for action in [ActionId::Disconnect, ActionId::End, ActionId::CloseGame] {
        assert_eq!(client.session_action(action).unwrap().state, State::Idle);
    }
    assert!(client.radeon().unwrap().writable_now);
    let write: SettingsWrite = serde_json::from_str(&fixture("settings_write")).unwrap();
    assert!(client.write_radeon(&write).unwrap().host_control);
    assert_eq!(client.restore_radeon().unwrap().revision, 7);

    let seen = host.seen.lock().unwrap();
    let requests: Vec<_> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect();
    assert_eq!(
        requests,
        [
            "GET /api/native/v1/capabilities",
            "GET /api/native/v1/library",
            "GET /api/native/v1/session",
            "POST /api/native/v1/session/disconnect",
            "POST /api/native/v1/session/end",
            "POST /api/native/v1/session/close-game",
            "GET /api/native/v1/radeon",
            "POST /api/native/v1/radeon/settings",
            "POST /api/native/v1/radeon/restore",
        ]
    );
    for request in seen.iter() {
        assert_eq!(
            request.client_certificate.as_deref(),
            Some(client_identity().certificate_der()),
            "{}",
            request.path
        );
        assert!(request.query.contains("uniqueid="), "{}", request.query);
        if request.method == "POST" {
            assert_eq!(
                request.content_type.as_deref(),
                Some("application/json"),
                "{}",
                request.path
            );
        } else {
            assert!(request.content_type.is_none() && request.body.is_empty());
        }
    }
    // Actions and restore post an empty object; a write posts the host's request type as it is.
    assert_eq!(seen[3].body, b"{}");
    assert_eq!(seen[8].body, b"{}");
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[7].body).unwrap(),
        serde_json::from_str::<Value>(&fixture("settings_write")).unwrap()
    );
    // The shared native-api request type accepts exactly what the client sent.
    assert!(serde_json::from_slice::<SettingsWrite>(&seen[7].body).is_ok());
}

#[test]
fn update_now_posts_the_games_install_id() {
    let host = serve(|method, path, body| match (method, path) {
        ("POST", "/api/native/v1/library/update") => {
            let request: nightjar_core::http::native_api::library::UpdateRequest =
                serde_json::from_slice(body).unwrap();
            if request.install_id == "a" {
                (200, fixture("library_update"))
            } else {
                (409, error_body(ErrorCode::HostInUse, "Hades is running."))
            }
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);
    assert!(client.update_game("a").unwrap().asked);
    assert!(matches!(
        client.update_game("b"),
        Err(Error::Api { error, .. }) if error.code == ErrorCode::HostInUse
    ));
}

#[test]
fn resume_is_not_a_native_post() {
    let host = serve(|_, _, _| (500, String::new()));
    let client = paired_client(&host);
    assert!(matches!(
        client.session_action(ActionId::Resume),
        Err(Error::InvalidArgument(_))
    ));
    assert!(host.seen.lock().unwrap().is_empty());
}

#[test]
fn a_targeted_quit_or_restore_posts_the_players_game_to_its_own_route_once() {
    use nightjar_core::http::native_api::session::GameTarget;
    for (action, endpoint) in [
        (ActionId::CloseGame, "/api/native/v1/session/quit-game"),
        (ActionId::End, "/api/native/v1/session/restore-pc"),
    ] {
        let host = serve(move |method, path, body| {
            assert_eq!((method, path), ("POST", endpoint));
            let target: GameTarget = serde_json::from_slice(body).unwrap();
            assert_eq!(
                target.to_string(),
                "42.30e6ba23-1050-46c1-8c28-994183afe3e0.2"
            );
            (
                409,
                error_body(ErrorCode::NoSession, "The running game changed."),
            )
        });
        let client = paired_client(&host);
        let target = GameTarget::parse("42.30e6ba23-1050-46c1-8c28-994183afe3e0.2").unwrap();
        let error = client
            .session_action_for(action, Some(&target))
            .unwrap_err();
        assert_eq!(error.http_status(), Some(409));
        assert!(matches!(
            client.session_action_for(ActionId::Disconnect, Some(&target)),
            Err(Error::InvalidArgument(_))
        ));
        assert_eq!(host.seen.lock().unwrap().len(), 1);
    }
}

#[test]
fn a_separate_quit_names_the_stream_and_cannot_fall_back_to_close_game() {
    use nightjar_core::http::native_api::session::GameTarget;
    let mut game = GameTarget::for_stream(42, "30e6ba23-1050-46c1-8c28-994183afe3e0");
    let expected = game.clone();
    let host = serve(move |method, path, body| {
        assert_eq!((method, path), ("POST", "/api/native/v1/session/quit-game"));
        assert_eq!(
            serde_json::from_slice::<GameTarget>(body).unwrap(),
            expected
        );
        (
            409,
            error_body(ErrorCode::NoSession, "The running game changed."),
        )
    });
    let client = paired_client(&host);
    let error = client
        .session_action_for(ActionId::CloseGame, Some(&game))
        .unwrap_err();
    assert_eq!(error.http_status(), Some(409));
    assert!(matches!(
        client.session_action_for(ActionId::End, Some(&game)),
        Err(Error::InvalidArgument(_))
    ));
    game.returns = 1;
    assert!(matches!(
        client.session_action_for(ActionId::CloseGame, Some(&game)),
        Err(Error::InvalidArgument(_))
    ));
    assert_eq!(host.seen.lock().unwrap().len(), 1);
}

#[test]
fn the_couch_menu_posts_open_and_wake_reads_the_targets() {
    let host = serve(|method, path, body| match (method, path) {
        ("POST", "/api/native/v1/session/couch-menu") => {
            let request: CouchMenuRequest = serde_json::from_slice(body).unwrap();
            (200, json!({ "open": request.open }).to_string())
        }
        ("GET", "/api/native/v1/wake") => (200, fixture("wake")),
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);
    assert_eq!(client.couch_menu(true).unwrap(), CouchMenu { open: true });
    let wake = client.wake().unwrap();
    assert_eq!(
        wake.targets
            .iter()
            .map(|target| target.mac.as_str())
            .collect::<Vec<_>>(),
        ["02:3C:5A:B7:2D:6E", "02:E0:4C:68:00:01"]
    );

    let seen = host.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .map(|s| format!("{} {}", s.method, s.path))
            .collect::<Vec<_>>(),
        [
            "POST /api/native/v1/session/couch-menu",
            "GET /api/native/v1/wake"
        ]
    );
    assert_eq!(seen[0].body, br#"{"open":true}"#);
    assert_eq!(seen[0].content_type.as_deref(), Some("application/json"));
}

#[test]
fn audio_reads_the_switches_and_writes_the_contracts_request() {
    let host = serve(|method, path, body| match (method, path) {
        ("GET", "/api/native/v1/audio") => (200, fixture("audio")),
        ("POST", "/api/native/v1/audio/settings") => {
            // The contract's request type, which the host parses and which refuses unknown fields,
            // takes the body.
            let write: AudioWrite = serde_json::from_slice(body).unwrap();
            assert_eq!(write.changes.len(), 2);
            (200, fixture("audio"))
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);
    let audio = client.audio().unwrap();
    assert_eq!(audio.revision, 3);
    let write: AudioWrite = serde_json::from_str(&fixture("audio_write")).unwrap();
    assert_eq!(client.write_audio(&write).unwrap(), audio);

    let seen = host.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .map(|s| format!("{} {}", s.method, s.path))
            .collect::<Vec<_>>(),
        [
            "GET /api/native/v1/audio",
            "POST /api/native/v1/audio/settings"
        ]
    );
    assert_eq!(seen[1].content_type.as_deref(), Some("application/json"));
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[1].body).unwrap(),
        serde_json::from_str::<Value>(&fixture("audio_write")).unwrap()
    );
}

#[test]
fn quick_suspend_reads_pauses_and_resumes_and_a_refusal_is_an_answer() {
    use nightjar_core::http::native_api::quick_suspend::{QuickSuspendRequest, SuspendState};
    let host = serve(|method, path, body| match (method, path) {
        ("GET", "/api/native/v1/session/suspend") => (200, fixture("quick_suspend")),
        ("POST", "/api/native/v1/session/suspend") => {
            // The contract's request, which refuses unknown fields, takes the body.
            let _: QuickSuspendRequest = serde_json::from_slice(body).unwrap();
            (200, fixture("quick_suspend_refused"))
        }
        ("POST", "/api/native/v1/session/resume") => (200, fixture("quick_suspend")),
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);
    let paused = client.quick_suspend().unwrap();
    assert_eq!(paused.state, SuspendState::Suspended);
    assert_eq!(paused.suspended_by.as_deref(), Some("Living room TV"));
    let refused = client.suspend_game().unwrap();
    assert_eq!(
        (refused.state, refused.reason.as_str()),
        (SuspendState::Refused, "anti_cheat_detected")
    );
    assert!(refused.message.is_some());
    assert_eq!(client.resume_game().unwrap(), paused);
    let seen = host.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .map(|s| format!("{} {}", s.method, s.path))
            .collect::<Vec<_>>(),
        [
            "GET /api/native/v1/session/suspend",
            "POST /api/native/v1/session/suspend",
            "POST /api/native/v1/session/resume"
        ]
    );
    assert_eq!(seen[1].content_type.as_deref(), Some("application/json"));
}

#[test]
fn a_refused_couch_menu_keeps_its_code() {
    for code in [
        ErrorCode::NoSession,
        ErrorCode::NotSessionOwner,
        ErrorCode::PermissionRequired,
        ErrorCode::TemporarilyUnavailable,
    ] {
        let host = serve(move |_, _, _| (code.status(), error_body(code, "Not now.")));
        let error = paired_client(&host).couch_menu(true).unwrap_err();
        assert_eq!(error.api_error().map(|api| api.code), Some(code));
        assert_eq!(error.http_status(), Some(code.status()));
    }
}

#[test]
fn error_answers_carry_the_code_and_the_status() {
    // The host answers each code with the status the crate says it does.
    let codes = [
        ErrorCode::NotPaired,
        ErrorCode::PermissionRequired,
        ErrorCode::HostControlRequired,
        ErrorCode::NotFound,
        ErrorCode::InvalidRequest,
        ErrorCode::InvalidValue,
        ErrorCode::NotWritable,
        ErrorCode::NoSession,
        ErrorCode::NotSessionOwner,
        ErrorCode::SessionBusy,
        ErrorCode::DriverRejected,
        ErrorCode::TemporarilyUnavailable,
        ErrorCode::Internal,
    ];
    for code in codes {
        let host = serve(move |_, _, _| (code.status(), error_body(code, "Plain English.")));
        let error = paired_client(&host).session().unwrap_err();
        let api = error
            .api_error()
            .unwrap_or_else(|| panic!("{code:?}: {error}"));
        assert_eq!((api.code, api.message.as_str()), (code, "Plain English."));
        assert_eq!(error.http_status(), Some(code.status()));
        assert_eq!(error.to_string(), "Plain English.");
    }

    // A code from a newer host keeps its status.
    let host = serve(|_, _, _| {
        (
            418,
            r#"{"error":{"code":"teapot","message":"A newer host.","retry_after_ms":250}}"#.into(),
        )
    });
    let error = paired_client(&host).library().unwrap_err();
    let api = error.api_error().unwrap();
    assert_eq!(
        (api.code, api.retry_after_ms),
        (ErrorCode::Unknown, Some(250))
    );
    assert_eq!(error.http_status(), Some(418));

    // A 404 with no error body is a host without the native API (2.6.x, Sunshine, Apollo).
    let host = serve(|_, _, _| (404, "<html>Not Found</html>".into()));
    let error = paired_client(&host).native_capabilities().unwrap_err();
    assert!(
        matches!(error, Error::NotFound(ref url) if url == "/api/native/v1/capabilities"),
        "{error:?}"
    );
    assert_eq!(error.http_status(), Some(404));

    // A proxy's empty 502 is a plain status error.
    let host = serve(|_, _, _| (502, String::new()));
    let error = paired_client(&host).radeon().unwrap_err();
    assert!(
        matches!(error, Error::Status { code: 502, .. }),
        "{error:?}"
    );
}

#[test]
fn every_request_is_a_full_handshake_with_the_client_certificate() {
    // Sunshine and Vibepollo identify the client per handshake and fail a resumed one with
    // internal_error (#39). The mock host offers resumption, as rustls does by default.
    let host = serve(|_, _, _| (200, fixture("session")));
    let client = paired_client(&host);
    for _ in 0..3 {
        client.session().unwrap();
    }
    let seen = host.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    for request in seen.iter() {
        assert_eq!(request.handshake, Some(rustls::HandshakeKind::Full));
        assert!(request.client_certificate.is_some());
    }
}

#[test]
fn a_resume_after_a_settings_change_asks_for_the_new_mode() {
    // Nightjar issue #85: the game started at 1080p60 keeps running, the settings change to
    // 1600p144, and the rejoin must ask a Sunshine-family host for the new mode as Moonlight's
    // /resume does; the host applies it there.
    let host = serve(|_, path, _| {
        match path {
        "/launch" => (200, "<root status_code=\"200\"><gamesession>1</gamesession><sessionUrl0>rtsp://127.0.0.1:48010</sessionUrl0></root>".into()),
        "/resume" => (200, "<root status_code=\"200\"><resume>1</resume><sessionUrl0>rtsp://127.0.0.1:48010</sessionUrl0></root>".into()),
        other => (404, other.to_owned()),
    }
    });
    let client = paired_client(&host);
    let info = ServerInfo::parse(
        "<root status_code=\"200\"><hostname>PC</hostname><appversion>7.1.431.-1</appversion>\
         <uniqueid>host</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_BUSY</state>\
         <currentgame>881448767</currentgame></root>",
        47989,
    )
    .unwrap();
    let first = LaunchRequest {
        app_id: 881448767,
        width: 1920,
        height: 1080,
        fps: 60,
        ..LaunchRequest::default()
    };
    assert!(client.launch(&first, &info).unwrap().is_some());
    let changed = LaunchRequest {
        width: 2560,
        height: 1600,
        fps: 144,
        ..first
    };
    assert!(client.resume(&changed, &info).unwrap().is_some());
    let seen = host.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].path, "/launch");
    assert!(
        seen[0].query.contains("&mode=1920x1080x60&"),
        "{}",
        seen[0].query
    );
    assert_eq!(seen[1].path, "/resume");
    assert!(
        seen[1].query.contains("&mode=2560x1600x144&"),
        "{}",
        seen[1].query
    );
    assert!(!seen[1].query.contains("1920x1080"), "{}", seen[1].query);
}

#[test]
fn an_unpaired_client_does_not_connect() {
    let client = HostClient::new("127.0.0.1", 1, client_identity())
        .unwrap()
        .with_https_port(1);
    assert!(matches!(client.session(), Err(Error::NotPaired)));
    assert!(matches!(
        client.write_radeon(&serde_json::from_str(&fixture("settings_write")).unwrap()),
        Err(Error::NotPaired)
    ));
}

#[test]
fn another_host_certificate_is_refused_for_every_native_call() {
    // The client pinned host_identity() at pairing; a host showing another certificate gets
    // no request through, whatever it would answer.
    let other = other_host_identity();
    assert_ne!(other.certificate_pem(), host_identity().certificate_pem());
    let host = serve_as(other, |_, _, _| (200, fixture("session")));
    let client = paired_client(&host);
    assert!(matches!(client.session(), Err(Error::CertificateMismatch)));
    assert!(matches!(
        client.session_action(ActionId::End),
        Err(Error::CertificateMismatch)
    ));
    assert!(matches!(
        client.native_capabilities(),
        Err(Error::CertificateMismatch)
    ));
    assert!(host.seen.lock().unwrap().is_empty());
}

// Stream DVR's calls.
#[path = "native_api/dvr.rs"]
mod dvr;
#[path = "native_api/session_controls.rs"]
mod session_controls;
#[path = "native_api/workstation_workspaces.rs"]
mod workstation_workspaces;

#[test]
fn rate_check_requires_an_offer_and_keeps_the_network_name_private() {
    use nightjar_policy::rate_check::AutoRate;
    use rubylight_native_api::auto_rate_check as wire;
    use std::{net::UdpSocket, time::Duration};

    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let port = server.local_addr().unwrap().port();
    let host = serve(move |method, path, body| {
        if path == "/launch" {
            return (
                200,
                r#"<root status_code="200"><gamesession>1</gamesession></root>"#.into(),
            );
        }
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/native/v1/session/auto-rate-check");
        assert_eq!(
            serde_json::from_slice::<Value>(body).unwrap(),
            json!({"wanted_kbps":28284,"link_mbps":0})
        );
        let mut offer: wire::Offer = serde_json::from_str(&fixture("auto_rate_check")).unwrap();
        offer.port = port;
        (200, serde_json::to_string(&offer).unwrap())
    });
    let pc = paired_client(&host);
    let server_info = |field: &str| {
        ServerInfo::parse(&format!(
        r#"<root status_code="200"><hostname>PC</hostname><appversion>7.1.431.-1</appversion><uniqueid>host</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state><currentgame>0</currentgame>{field}</root>"#
    ), 47989).unwrap()
    };
    let legacy = server_info("");
    let supported = server_info("<AutoRateCheckVersion>1</AutoRateCheckVersion>");
    let plan = AutoRate {
        wanted_kbps: 28284,
        path: "private-network".into(),
        ..Default::default()
    };
    assert!(!pc.check_auto_rate(&legacy.capabilities, &plan));
    assert!(!pc.check_auto_rate(
        &supported.capabilities,
        &AutoRate {
            mobile: true,
            ..plan.clone()
        }
    ));
    assert!(host.seen.lock().unwrap().is_empty());

    let cancel = pc.canceller();
    let worker = std::thread::spawn(move || {
        let mut buf = [0; wire::HEADER];
        let (_, client) = server.recv_from(&mut buf).unwrap();
        let (token, hello) = wire::Message::decode(&buf).unwrap();
        assert_eq!(hello, wire::Message::Hello);
        // Lose the first Hello. A second must arrive on the same socket.
        assert_eq!(server.recv_from(&mut buf).unwrap().1, client);
        assert_eq!(wire::Message::decode(&buf), Some((token, hello)));
        server
            .send_to(&wire::Message::Challenge(42).encode(token), client)
            .unwrap();
        server.recv_from(&mut buf).unwrap();
        assert_eq!(
            wire::Message::decode(&buf),
            Some((token, wire::Message::Start(42)))
        );
        cancel.cancel_nowait();
        server.recv_from(&mut buf).unwrap();
        assert_eq!(
            wire::Message::decode(&buf),
            Some((token, wire::Message::Cancel))
        );
    });
    assert!(!pc.check_auto_rate(&supported.capabilities, &plan));
    worker.join().unwrap();

    let launcher = paired_client(&host);
    let request = LaunchRequest {
        app_id: 1,
        auto_rate: Some(plan),
        ..Default::default()
    };
    launcher.launch(&request, &legacy).unwrap();
    launcher.launch(&request, &supported).unwrap();
    launcher
        .launch(
            &LaunchRequest {
                auto_rate: None,
                ..request
            },
            &supported,
        )
        .unwrap();
    let seen = host.seen.lock().unwrap();
    assert_eq!(seen.len(), 4);
    assert!(!seen[1].query.contains("rlAutoRate"));
    assert!(seen[2].query.contains("rlAutoRateKbps=28284"));
    assert!(!seen[2].query.contains("rlAutoRateTicket"));
    assert!(!seen[2].query.contains("private-network"));
    assert!(!seen[3].query.contains("rlAutoRate"));
}
