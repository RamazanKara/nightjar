//! Desktop wording around the shared wake-relay worker status.

use super::*;

#[test]
fn problem_kinds_map_to_desktop_words() {
    assert_eq!(
        format_problem(&Problem::NoLan),
        tr("This computer has no active IPv4 network for magic packets.")
    );
    assert_eq!(
        format_problem(&Problem::Socket("bind".into())),
        trf("Could not start wake relay socket: {}", &[&"bind"])
    );
    assert_eq!(format_problem(&Problem::Text("boom".into())), "boom");
}

#[test]
fn worker_status_maps_to_view_fields_and_last_wake() {
    let status = WorkerStatus {
        running: true,
        paused_for_stream: true,
        conflict: false,
        targets: 1,
        devices: 2,
        refused: 3,
        last_wake: Some(("Gaming PC".into(), 100, Status::HostAwake)),
        symmetric_nat: true,
        problem: Some(Problem::Text("stun failed".into())),
        has_saved: true,
        busy: false,
    };
    let view = view_from(&status);
    assert!(view.running);
    assert!(view.paused_for_stream);
    assert_eq!(view.targets, 1);
    assert_eq!(view.devices, 2);
    assert_eq!(view.refused, 3);
    assert!(view.has_saved);
    assert!(view.symmetric_nat);
    assert_eq!(view.error.as_deref(), Some("stun failed"));
    assert_eq!(
        view.last_wake,
        Some(format!("Gaming PC: {}", wake_summary(Status::HostAwake)))
    );
}

#[test]
fn leave_failures_are_worded_for_desktop() {
    assert_eq!(
        format_leave_failure(&LeaveFailure::Busy),
        tr("Another Nightjar wake relay is running. Stop nightjar wake-relay first.")
    );
    assert_eq!(
        format_leave_failure(&LeaveFailure::Remove("gone".into())),
        "gone"
    );
    let hosts = LeaveFailure::Hosts(vec![
        LeaveHostFailure::NotPaired {
            name: "Living Room".into(),
        },
        LeaveHostFailure::Failed {
            name: "Gaming PC".into(),
            why: "offline".into(),
        },
    ]);
    let text = format_leave_failure(&hosts);
    assert!(text.contains("Living Room"));
    assert!(text.contains(&trf(
        "{}: not paired anymore; remove it in the PC’s console",
        &[&"Living Room"]
    )));
    assert!(text.contains("Gaming PC: offline"));
}
