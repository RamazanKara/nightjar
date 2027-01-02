//! Physical monitor privacy curtain confirmation and mode cycling policy.
//!
//! A legacy host can acknowledge a mode but cannot attest to full coverage, and
//! omits `privacy_curtain_modes` (implying both `blank` and `poster`). A host
//! that only supports `blank` (such as macOS) cycles `Off -> Blank -> Off`.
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

/// Next mode to send when cycling the privacy curtain button.
///
/// - Confirmed `Off` advances to the first offered active mode (`Blank`, or `Poster` if only
///   `Poster` were offered); inconsistent active/covered `Off` resets safely to `Off`.
/// - An offered active mode advances to the next offered active mode, or back to `Off` after the
///   last one (`Off -> Blank -> Off` when `offered == [Blank]`; `Off -> Blank -> Poster -> Off`
///   when `offered == [Blank, Poster]`).
/// - Unoffered active modes and `Unknown` reset safely to `Off`.
pub fn next_mode(status: &Status, offered: &[Mode]) -> Mode {
    let active_modes: Vec<Mode> = offered
        .iter()
        .copied()
        .filter(|m| matches!(m, Mode::Blank | Mode::Poster))
        .collect();
    if active_modes.is_empty() {
        return Mode::Off;
    }
    match status.mode {
        Mode::Off => {
            if status.active || status.monitors_covered > 0 {
                Mode::Off
            } else {
                active_modes[0]
            }
        }
        Mode::Blank | Mode::Poster => match active_modes.iter().position(|&m| m == status.mode) {
            Some(idx) if idx + 1 < active_modes.len() => active_modes[idx + 1],
            _ => Mode::Off,
        },
        Mode::Unknown => Mode::Off,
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

#[test]
fn next_mode_cycles_only_through_offered_modes() {
    let status = |mode, active, covered| Status {
        mode,
        active,
        emergency_dismissed: false,
        can_toggle: true,
        monitors_covered: covered,
        monitors_total: None,
        coverage_complete: None,
    };

    let both = [Mode::Blank, Mode::Poster];
    assert_eq!(next_mode(&status(Mode::Off, false, 0), &both), Mode::Blank);
    assert_eq!(next_mode(&status(Mode::Off, true, 1), &both), Mode::Off);
    assert_eq!(
        next_mode(&status(Mode::Blank, true, 1), &both),
        Mode::Poster
    );
    assert_eq!(
        next_mode(&status(Mode::Blank, false, 0), &both),
        Mode::Poster
    );
    assert_eq!(next_mode(&status(Mode::Poster, true, 1), &both), Mode::Off);
    assert_eq!(
        next_mode(&status(Mode::Unknown, false, 0), &both),
        Mode::Off
    );

    let blank_only = [Mode::Blank];
    assert_eq!(
        next_mode(&status(Mode::Off, false, 0), &blank_only),
        Mode::Blank
    );
    assert_eq!(
        next_mode(&status(Mode::Off, true, 1), &blank_only),
        Mode::Off
    );
    assert_eq!(
        next_mode(&status(Mode::Blank, true, 1), &blank_only),
        Mode::Off
    );
    assert_eq!(
        next_mode(&status(Mode::Blank, false, 0), &blank_only),
        Mode::Off
    );
    assert_eq!(
        next_mode(&status(Mode::Poster, true, 1), &blank_only),
        Mode::Off
    );
    assert_eq!(
        next_mode(&status(Mode::Unknown, false, 0), &blank_only),
        Mode::Off
    );
    assert_eq!(next_mode(&status(Mode::Off, false, 0), &[]), Mode::Off);
}
