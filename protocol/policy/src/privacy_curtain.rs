//! A legacy host can acknowledge a mode but cannot attest to full coverage.
use rubylight_native_api::privacy_curtain::{
    PrivacyCurtainMode as Mode, PrivacyCurtainStatus as Status,
};

pub fn confirmed(status: &Status, requested: Mode) -> bool {
    if status.mode != requested {
        return false;
    }
    match requested {
        Mode::Off => !status.active && status.monitors_covered == 0,
        Mode::Unknown => false,
        Mode::Blank | Mode::Poster => {
            status.active
                && !status.emergency_dismissed
                && status.monitors_covered > 0
                && match (status.monitors_total, status.coverage_complete) {
                    (None, None) => true,
                    (Some(total), Some(true)) => total == status.monitors_covered,
                    _ => false,
                }
        }
    }
}

#[test]
fn privacy_curtain_requires_consistent_evidence_when_available() {
    let mut s = Status {
        mode: Mode::Blank,
        active: true,
        emergency_dismissed: false,
        can_toggle: true,
        monitors_covered: 1,
        monitors_total: None,
        coverage_complete: None,
    };
    assert!(confirmed(&s, Mode::Blank));
    s.monitors_total = Some(2);
    assert!(!confirmed(&s, Mode::Blank));
    s.coverage_complete = Some(true);
    assert!(!confirmed(&s, Mode::Blank));
    s.monitors_covered = 2;
    assert!(confirmed(&s, Mode::Blank));
    assert!(!confirmed(&s, Mode::Poster));
    s.coverage_complete = Some(false);
    assert!(!confirmed(&s, Mode::Blank));
}
