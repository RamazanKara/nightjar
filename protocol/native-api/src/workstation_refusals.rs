//! The codes that travel beside the PC's Work refusals, so a client can say each
//! one in its user's language. The words stay in the reply: older clients and
//! codes a client doesn't know show those. A code is never renamed or reused.

pub const APPROVAL_COOLDOWN: &str = "The PC declined. Wait 60 seconds before asking again.";

/// Windows had no sign-in to pass on to the second desktop. Its own window asks for the password,
/// after a press on the PC's Second desktop page.
pub const PASSWORD_NEEDED: &str = "Windows needs its password before the second desktop can start. Somebody at the PC has to open Second desktop in the Rubylight console and enter it there.";

/// Every refusal the PC sends a device, as `(code, the PC's sentence)`.
pub const SENTENCES: &[(&str, &str)] = &[
    (
        "not_allowed",
        "This device's second desktop grant does not allow that action.",
    ),
    ("approval_cooldown", APPROVAL_COOLDOWN),
    (
        "confirm_restart",
        "Restart the second desktop and reopen its apps?",
    ),
    (
        "confirm_end",
        "End the second desktop and risk losing unsaved changes?",
    ),
    (
        "changed",
        "The second desktop changed on the PC since the last refresh.",
    ),
    (
        "blocked",
        "The second desktop is waiting for the PC to repeat its safety checks.",
    ),
    (
        "already_attached",
        "This device is already connected to the second desktop.",
    ),
    ("other_controls", "Another device controls the second desktop."),
    ("not_running", "The second desktop isn’t running on this PC."),
    ("not_running", "No second desktop session is active on this PC."),
    (
        "handoff_controller_only",
        "Only the device in control can hand over the second desktop.",
    ),
    (
        "no_other_controller",
        "No other device controls the second desktop.",
    ),
    ("not_attached", "This device isn’t connected to the second desktop."),
    (
        "end_controller_only",
        "Only the device in control can end or restart the second desktop.",
    ),
    (
        "presentation_controller_only",
        "Only the device in control can change how the second desktop is displayed.",
    ),
    (
        "no_window_start",
        "The second desktop didn't start, because its program opened no window that can be shown. Try again.",
    ),
    (
        "no_window",
        "The second desktop is still running on the PC, but none of its windows can be shown right now. Try again in a moment.",
    ),
    (
        "desktop_unavailable",
        "Full desktop presentation is not available on this host.",
    ),
    (
        "viewers_changed",
        "The active viewer list changed before switching to the full desktop. Refresh and retry.",
    ),
    (
        "confirm_viewers",
        "Confirm whether to disconnect or reauthorize active viewers before sharing the full desktop.",
    ),
    (
        "ending",
        "The second desktop is ending on the PC. Try again in a moment.",
    ),
    ("password_needed", PASSWORD_NEEDED),
];

// Older hosts and saved replies use these sentences with the same stable codes.
const LEGACY: &[(&str, &str)] = &[
    (
        "not_allowed",
        "An active second desktop grant is required.",
    ),
    ("not_allowed", "An active Work grant is required."),
    ("not_allowed", "An active Work Grant is required."),
    (
        "changed",
        "The second desktop changed on the PC, so check its status before continuing.",
    ),
    (
        "not_allowed",
        "This device's Work grant does not allow that action.",
    ),
    ("confirm_restart", "Restart Work and reopen its apps?"),
    ("confirm_end", "End Work and risk losing unsaved changes?"),
    ("changed", "Work changed on the PC since the last refresh."),
    (
        "blocked",
        "Work is waiting for the PC to repeat its safety checks.",
    ),
    (
        "already_attached",
        "This device is already connected to Work.",
    ),
    ("other_controls", "Another device controls Work."),
    ("not_running", "Work isn’t running on this PC."),
    ("not_running", "No Work session is active on this PC."),
    (
        "handoff_controller_only",
        "Only the device in control can hand over Work.",
    ),
    ("no_other_controller", "No other device controls Work."),
    ("not_attached", "This device isn’t connected to Work."),
    (
        "end_controller_only",
        "Only the device in control can end or restart Work.",
    ),
    (
        "presentation_controller_only",
        "Only the device in control can change how Work is displayed.",
    ),
    (
        "no_window_start",
        "Work didn't start, because its program opened no window that can be shown. Try again.",
    ),
    (
        "no_window",
        "Work is still running on the PC, but none of its windows can be shown right now. Try again in a moment.",
    ),
    ("ending", "Work is ending on the PC. Try again in a moment."),
    (
        "password_needed",
        "Windows needs its password before Work can start. Somebody at the PC has to open Work in the Rubylight console and enter it there.",
    ),
    (
        "confirm_restart",
        "Confirm that you want to restart the workstation. Its apps will stop and start again.",
    ),
    (
        "confirm_end",
        "Confirm that you want to end the workstation. Unsaved work may be lost.",
    ),
    (
        "changed",
        "The workstation changed since this device last read its status. Refresh and retry.",
    ),
    (
        "blocked",
        "The workstation is blocked until its isolation is re-verified.",
    ),
    (
        "already_attached",
        "This device already holds a workstation attachment.",
    ),
    ("other_controls", "Another device controls the workstation."),
    ("not_running", "No workstation is running on this PC."),
    (
        "handoff_controller_only",
        "Only the controller can hand off control.",
    ),
    (
        "no_other_controller",
        "No other device controls the workstation.",
    ),
    (
        "not_attached",
        "This device holds no workstation attachment.",
    ),
    (
        "end_controller_only",
        "Only the controller can end or restart the workstation.",
    ),
    (
        "not_running",
        "No active workstation is running on this PC.",
    ),
    (
        "presentation_controller_only",
        "Only the controller can change the workstation presentation.",
    ),
];

/// The code for one of the PC's sentences, including earlier host wording.
pub fn code_for(sentence: &str) -> Option<&'static str> {
    SENTENCES
        .iter()
        .chain(LEGACY)
        .find(|(_, words)| *words == sentence)
        .map(|(code, _)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_work_refusals_keep_their_codes_without_becoming_current_copy() {
        for &(code, current) in SENTENCES {
            assert_eq!(code_for(current), Some(code), "{current}");
        }
        for &(code, previous) in LEGACY {
            assert_eq!(code_for(previous), Some(code), "{previous}");
            assert!(
                SENTENCES.iter().any(|&(active, _)| active == code),
                "{code}"
            );
            assert!(SENTENCES.iter().all(|&(_, words)| words != previous));
        }
        assert_eq!(code_for("Unknown Work refusal."), None);
    }
}
