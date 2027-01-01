//! Nightjar's own words for the codes the PC sends beside its Work refusals.

use nightjar_desktop_config::strings::en;

/// `None` for a code this Nightjar doesn't know: the PC's words are shown then.
pub fn refusal_words(code: &str) -> Option<&'static str> {
    Some(match code {
        "not_allowed" => en("This device's Work grant does not allow that action."),
        "approval_cooldown" => en("The PC declined. Wait 60 seconds before asking again."),
        "confirm_restart" => en("Restart Work and reopen its apps?"),
        "confirm_end" => en("End Work and risk losing unsaved changes?"),
        "changed" => en("Work changed on the PC since the last refresh."),
        "blocked" => en("Work is waiting for the PC to repeat its safety checks."),
        "already_attached" => en("This device is already connected to Work."),
        "other_controls" => en("Another device controls Work."),
        "not_running" => en("Work isn’t running on this PC."),
        "handoff_controller_only" => en("Only the device in control can hand over Work."),
        "no_other_controller" => en("No other device controls Work."),
        "not_attached" => en("This device isn’t connected to Work."),
        "end_controller_only" => en("Only the device in control can end or restart Work."),
        "presentation_controller_only" => {
            en("Only the device in control can change how Work is displayed.")
        }
        "no_window_start" => en(
            "Work didn't start, because its program opened no window that can be shown. Try again.",
        ),
        "no_window" => en(
            "Work is still running on the PC, but none of its windows can be shown right now. Try again in a moment.",
        ),
        "desktop_unavailable" => en("Full desktop presentation is not available on this host."),
        "viewers_changed" => en("The viewers changed before the desktop switch."),
        "confirm_viewers" => en(
            "Confirm whether to disconnect or reauthorize active viewers before sharing the full desktop.",
        ),
        "ending" => en("Work is ending on the PC. Try again in a moment."),
        "password_needed" => en(
            "Windows needs its password first. Somebody at the PC has to open Work in the Rubylight console and enter it there.",
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::native_api::workstation_refusals::SENTENCES;
    use nightjar_desktop_config::strings::{Lang, translate};

    /// Every code the PC can send has Nightjar's words on the computer, in every
    /// language, and on Android.
    #[test]
    fn every_code_has_words_on_computers_and_android() {
        let android = include_str!("../../../../app/src/main/res/values/strings.xml");
        for (code, _) in SENTENCES {
            let words = refusal_words(code).unwrap_or_else(|| panic!("no words: {code}"));
            assert_ne!(translate(Lang::De, words), words, "{code}");
            assert!(
                android.contains(&format!("\"ws_refused_{code}\"")),
                "no Android text: {code}"
            );
        }
        assert_eq!(refusal_words("from_a_newer_pc"), None);
    }
}
