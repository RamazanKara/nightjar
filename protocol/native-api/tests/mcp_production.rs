//! Exercise the library as a packaged program links it, without unit-test fixtures.
#![cfg(not(feature = "test-control-fixtures"))]

use rubylight_native_api::mcp_ipc::{AgentGuard, AgentGuardConfig, AgentState};

#[test]
fn an_old_config_cannot_bypass_consent_on_construction_or_reload() {
    let old = AgentGuardConfig {
        enabled: true,
        require_session_approval: false,
        ..Default::default()
    };
    let mut guard = AgentGuard::new(old.clone());
    assert!(guard.config().require_session_approval);
    assert_eq!(
        guard.request_control(1, None).unwrap(),
        AgentState::AwaitingApproval
    );
    guard.release_control(2);
    guard.update_config(old);
    assert_eq!(
        guard.request_control(3, None).unwrap(),
        AgentState::AwaitingApproval
    );
}
