//! Loopback HTTPS contract tests for live privacy curtain and live monitor switcher native calls.

use super::*;

#[test]
fn privacy_curtain_reads_toggles_and_validates_mode() {
    use nightjar_core::http::native_api::privacy_curtain::{
        PrivacyCurtainMode, PrivacyCurtainStatus, PrivacyCurtainToggleRequest,
    };

    let host = serve(|method, path, body| match (method, path) {
        ("GET", "/api/native/v1/session/privacy-curtain") => (200, fixture("privacy_curtain")),
        ("POST", "/api/native/v1/session/privacy-curtain") => {
            let req: PrivacyCurtainToggleRequest = serde_json::from_slice(body).unwrap();
            match req.mode {
                PrivacyCurtainMode::Blank => (
                    200,
                    json!({
                        "mode": "blank",
                        "active": true,
                        "emergency_dismissed": false,
                        "can_toggle": true,
                        "monitors_covered": 2
                    })
                    .to_string(),
                ),
                PrivacyCurtainMode::Poster => (
                    409,
                    error_body(ErrorCode::NotSessionOwner, "Not the session owner."),
                ),
                _ => (200, fixture("privacy_curtain")),
            }
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);

    // Unknown mode is rejected locally before contacting the host.
    assert!(matches!(
        client.set_privacy_curtain(PrivacyCurtainMode::Unknown),
        Err(Error::InvalidArgument(_))
    ));
    assert!(host.seen.lock().unwrap().is_empty());

    let initial: PrivacyCurtainStatus = client.privacy_curtain().unwrap();
    assert_eq!(initial.mode, PrivacyCurtainMode::Off);
    assert!(!initial.active);

    let blank = client
        .set_privacy_curtain(PrivacyCurtainMode::Blank)
        .unwrap();
    assert_eq!(blank.mode, PrivacyCurtainMode::Blank);
    assert!(blank.active && blank.can_toggle);
    assert_eq!(blank.monitors_covered, 2);

    match client.set_privacy_curtain(PrivacyCurtainMode::Poster) {
        Err(Error::Api { status: 409, error }) => {
            assert_eq!(error.code, ErrorCode::NotSessionOwner);
        }
        other => panic!("{other:?}"),
    }

    let seen = host.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .map(|s| format!("{} {}", s.method, s.path))
            .collect::<Vec<_>>(),
        [
            "GET /api/native/v1/session/privacy-curtain",
            "POST /api/native/v1/session/privacy-curtain",
            "POST /api/native/v1/session/privacy-curtain",
        ]
    );
    assert_eq!(seen[1].body, br#"{"mode":"blank"}"#);
    assert_eq!(seen[1].content_type.as_deref(), Some("application/json"));
}

#[test]
fn frame_generation_reads_switches_and_keeps_the_base_rate_in_its_limits() {
    use nightjar_core::http::native_api::frame_generation::{
        FrameGenerationRequest, FrameGenerationState,
    };

    let host = serve(|method, path, body| match (method, path) {
        ("GET", "/api/native/v1/session/frame-generation") => (200, fixture("frame_generation")),
        ("POST", "/api/native/v1/session/frame-generation") => {
            let req: FrameGenerationRequest = serde_json::from_slice(body).unwrap();
            if req.enabled {
                (200, fixture("frame_generation"))
            } else {
                (
                    403,
                    error_body(ErrorCode::HostControlRequired, "Host control is off."),
                )
            }
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);
    let ask = |enabled, base_fps| {
        client.set_frame_generation(&FrameGenerationRequest { enabled, base_fps })
    };

    // A rate no PC takes is refused before anything is sent.
    for base in [0, 9, 481] {
        assert!(matches!(
            ask(true, Some(base)),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(host.seen.lock().unwrap().is_empty());

    let read = client.frame_generation().unwrap();
    assert_eq!(read.state, FrameGenerationState::On);
    assert_eq!((read.base_fps, read.target_fps), (Some(60), 165));
    assert_eq!(ask(true, Some(60)).unwrap(), read);
    match ask(false, None) {
        Err(Error::Api { status: 403, error }) => {
            assert_eq!(error.code, ErrorCode::HostControlRequired);
        }
        other => panic!("{other:?}"),
    }

    let seen = host.seen.lock().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[1].body).unwrap(),
        json!({ "enabled": true, "base_fps": 60 })
    );
    assert_eq!(seen[1].content_type.as_deref(), Some("application/json"));
}

#[test]
fn the_monitors_to_start_on_are_read_before_a_launch() {
    use nightjar_core::http::native_api::launch_monitor::LaunchDisplay;

    let host = serve(|method, path, _| match (method, path) {
        ("GET", "/api/native/v1/session/launch-monitors") => (200, fixture("launch_monitors")),
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let listed = paired_client(&host).launch_monitors().unwrap();
    assert_eq!(listed.monitors.len(), 2);
    assert!(listed.monitors[0].primary && !listed.monitors[1].primary);
    assert_eq!(listed.display, LaunchDisplay::Monitor);

    // An older PC has no such answer, and that is an error rather than an empty list.
    let old = serve(|_, _, _| (404, error_body(ErrorCode::NotFound, "no")));
    assert!(matches!(
        paired_client(&old).launch_monitors(),
        Err(Error::Api { status: 404, .. })
    ));
}

#[test]
fn monitor_switch_lists_switches_and_validates_display_name() {
    use nightjar_core::http::native_api::monitor_switch::{
        StreamDisplaysResponse, SwitchDisplayRequest,
    };

    let host = serve(|method, path, body| match (method, path) {
        ("GET", "/api/native/v1/session/displays") => (200, fixture("monitor_switch")),
        ("POST", "/api/native/v1/session/displays/switch") => {
            let req: SwitchDisplayRequest = serde_json::from_slice(body).unwrap();
            if req.name == r"\\.\DISPLAY2" {
                let mut switched: StreamDisplaysResponse =
                    serde_json::from_str(&fixture("monitor_switch")).unwrap();
                switched.current_display = Some(r"\\.\DISPLAY2".into());
                switched.displays[0].current = false;
                switched.displays[1].current = true;
                (200, serde_json::to_string(&switched).unwrap())
            } else {
                (
                    404,
                    error_body(ErrorCode::NotFound, "No active display with that name."),
                )
            }
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);

    // Blank names are refused locally before touching the network.
    for empty in ["", "   "] {
        assert!(matches!(
            client.switch_session_display(empty),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(host.seen.lock().unwrap().is_empty());

    let listed = client.session_displays().unwrap();
    assert!(listed.eligible);
    assert_eq!(listed.current_display.as_deref(), Some(r"\\.\DISPLAY1"));
    assert_eq!(listed.displays.len(), 2);

    let switched = client.switch_session_display(r"  \\.\DISPLAY2 ").unwrap();
    assert_eq!(switched.current_display.as_deref(), Some(r"\\.\DISPLAY2"));
    assert!(!switched.displays[0].current && switched.displays[1].current);

    match client.switch_session_display(r"\\.\DISPLAY9") {
        Err(Error::Api { status: 404, error }) => assert_eq!(error.code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }

    let seen = host.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .map(|s| format!("{} {}", s.method, s.path))
            .collect::<Vec<_>>(),
        [
            "GET /api/native/v1/session/displays",
            "POST /api/native/v1/session/displays/switch",
            "POST /api/native/v1/session/displays/switch",
        ]
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[1].body).unwrap(),
        json!({ "name": r"\\.\DISPLAY2" })
    );
    assert_eq!(seen[1].content_type.as_deref(), Some("application/json"));
}

#[test]
fn workstation_agent_reads_status_and_dispatches_actions() {
    use nightjar_core::http::native_api::workstation_agent::{
        WorkstationAgentAction, WorkstationAgentActionRequest, WorkstationAgentState,
        WorkstationAgentStatus,
    };

    let host = serve(|method, path, body| match (method, path) {
        ("GET", "/api/native/v1/workstation/agent") => {
            let mut status: WorkstationAgentStatus =
                serde_json::from_str(&fixture("workstation_agent")).unwrap();
            status.state = WorkstationAgentState::AwaitingApproval;
            status.active = false;
            status.awaiting_approval = true;
            status.pending_request_id = Some("req-2".into());
            (200, serde_json::to_string(&status).unwrap())
        }
        ("POST", "/api/native/v1/workstation/agent") => {
            let req: WorkstationAgentActionRequest = serde_json::from_slice(body).unwrap();
            let mut status: WorkstationAgentStatus =
                serde_json::from_str(&fixture("workstation_agent")).unwrap();
            match req.action {
                WorkstationAgentAction::Takeover => {
                    status.state = WorkstationAgentState::Killed;
                    status.active = false;
                    status.killed = true;
                    status.pending_request_id = None;
                    (200, serde_json::to_string(&status).unwrap())
                }
                WorkstationAgentAction::Approve => match req.request_id.as_deref() {
                    Some("req-2") => {
                        status.state = WorkstationAgentState::Active;
                        status.active = true;
                        status.awaiting_approval = false;
                        status.pending_request_id = None;
                        (200, serde_json::to_string(&status).unwrap())
                    }
                    Some("req-1") => (
                        409,
                        error_body(
                            ErrorCode::RevisionConflict,
                            "stale approval request_id: pending agent control request changed",
                        ),
                    ),
                    Some("req-forbidden") => (
                        403,
                        error_body(
                            ErrorCode::HostControlRequired,
                            "Turn on Host control for this device in the Rubylight console.",
                        ),
                    ),
                    _ => (
                        409,
                        error_body(
                            ErrorCode::RevisionConflict,
                            "approval requires a matching pending request_id",
                        ),
                    ),
                },
                WorkstationAgentAction::Reset => (
                    503,
                    error_body(
                        ErrorCode::TemporarilyUnavailable,
                        "Host AI agent control is disabled.",
                    ),
                ),
                _ => (200, serde_json::to_string(&status).unwrap()),
            }
        }
        other => (404, error_body(ErrorCode::NotFound, &format!("{other:?}"))),
    });
    let client = paired_client(&host);

    // Local client guard refuses unbound Approve before touching the network.
    for missing in [None, Some(""), Some("   ")] {
        assert!(matches!(
            client.workstation_agent_action(WorkstationAgentAction::Approve, missing),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(host.seen.lock().unwrap().is_empty());

    let initial = client.workstation_agent_status().unwrap();
    assert!(initial.available);
    assert_eq!(initial.state, WorkstationAgentState::AwaitingApproval);
    assert!(initial.awaiting_approval);
    assert_eq!(initial.pending_request_id.as_deref(), Some("req-2"));

    // Stale request_id surfaces HTTP 409 Conflict distinctly.
    match client.workstation_agent_action(WorkstationAgentAction::Approve, Some("req-1")) {
        Err(Error::Api { status: 409, error }) => {
            assert_eq!(error.code, ErrorCode::RevisionConflict);
        }
        other => panic!("expected 409 conflict, got {other:?}"),
    }

    // Matching request_id succeeds and clears pending_request_id.
    let approved = client
        .workstation_agent_action(WorkstationAgentAction::Approve, Some(" req-2 "))
        .unwrap();
    assert_eq!(approved.state, WorkstationAgentState::Active);
    assert!(approved.active && !approved.awaiting_approval);
    assert_eq!(approved.pending_request_id, None);

    let killed = client
        .workstation_agent_action(WorkstationAgentAction::Takeover, None)
        .unwrap();
    assert_eq!(killed.state, WorkstationAgentState::Killed);
    assert!(killed.killed && !killed.active);

    // 403 and 503 propagate distinctly.
    match client.workstation_agent_action(WorkstationAgentAction::Approve, Some("req-forbidden")) {
        Err(Error::Api { status: 403, error }) => {
            assert_eq!(error.code, ErrorCode::HostControlRequired);
        }
        other => panic!("{other:?}"),
    }
    match client.workstation_agent_action(WorkstationAgentAction::Reset, None) {
        Err(Error::Api { status: 503, error }) => {
            assert_eq!(error.code, ErrorCode::TemporarilyUnavailable);
        }
        other => panic!("expected 503 temporarily_unavailable, got {other:?}"),
    }

    let seen = host.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .map(|s| format!("{} {}", s.method, s.path))
            .collect::<Vec<_>>(),
        [
            "GET /api/native/v1/workstation/agent",
            "POST /api/native/v1/workstation/agent",
            "POST /api/native/v1/workstation/agent",
            "POST /api/native/v1/workstation/agent",
            "POST /api/native/v1/workstation/agent",
            "POST /api/native/v1/workstation/agent",
        ]
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[1].body).unwrap(),
        json!({"action": "approve", "request_id": "req-1"})
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[2].body).unwrap(),
        json!({"action": "approve", "request_id": "req-2"})
    );
    assert_eq!(seen[3].body, br#"{"action":"takeover"}"#);
    assert_eq!(seen[3].content_type.as_deref(), Some("application/json"));
}
