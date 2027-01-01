//! Nightjar's own words for the codes the PC sends beside its Work refusals.

use nightjar_desktop_config::strings::en;

/// `None` for a code this Nightjar doesn't know: the PC's words are shown then.
pub fn refusal_words(code: &str) -> Option<&'static str> {
    Some(match code {
        "not_allowed" => en("This device's second desktop grant does not allow that action."),
        "approval_cooldown" => en("The PC declined. Wait 60 seconds before asking again."),
        "confirm_restart" => en("Restart the second desktop and reopen its apps?"),
        "confirm_end" => en("End the second desktop and risk losing unsaved changes?"),
        "changed" => en("The second desktop changed on the PC since the last refresh."),
        "blocked" => en("The second desktop is waiting for the PC to repeat its safety checks."),
        "already_attached" => en("This device is already connected to the second desktop."),
        "other_controls" => en("Another device controls the second desktop."),
        "not_running" => en("The second desktop isn’t running on this PC."),
        "handoff_controller_only" => en("Only the device in control can hand over the second desktop."),
        "no_other_controller" => en("No other device controls the second desktop."),
        "not_attached" => en("This device isn’t connected to the second desktop."),
        "end_controller_only" => en("Only the device in control can end or restart the second desktop."),
        "presentation_controller_only" => {
            en("Only the device in control can change how the second desktop is displayed.")
        }
        "no_window_start" => en(
            "The second desktop didn't start, because its program opened no window that can be shown. Try again.",
        ),
        "no_window" => en(
            "The second desktop is still running on the PC, but none of its windows can be shown right now. Try again in a moment.",
        ),
        "desktop_unavailable" => en("Full desktop presentation is not available on this host."),
        "viewers_changed" => en("The viewers changed before the desktop switch."),
        "confirm_viewers" => en(
            "Confirm whether to disconnect or reauthorize active viewers before sharing the full desktop.",
        ),
        "ending" => en("The second desktop is ending on the PC. Try again in a moment."),
        "password_needed" => en(
            "Windows needs its password first. Somebody at the PC has to open Second desktop in the Rubylight console and enter it there.",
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
    /// language, and on Android in every language.
    #[test]
    fn every_code_has_words_on_computers_and_android() {
        use nightjar_core::http::native_api::workstation_refusals::code_for;
        let android_dirs = [
            "values",
            "values-de",
            "values-es",
            "values-fr",
            "values-it",
            "values-ja",
            "values-ko",
            "values-pl",
            "values-pt-rBR",
            "values-ru",
            "values-tr",
            "values-uk",
            "values-vi",
            "values-zh-rCN",
            "values-zh-rTW",
        ];
        let res_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../app/src/main/res");
        let android_files: Vec<(String, String)> = android_dirs
            .iter()
            .map(|dir| {
                let text = std::fs::read_to_string(res_root.join(dir).join("strings.xml"))
                    .unwrap_or_else(|e| panic!("{dir}/strings.xml: {e}"));
                ((*dir).to_owned(), text)
            })
            .collect();
        for (code, _) in SENTENCES {
            let words = refusal_words(code).unwrap_or_else(|| panic!("no words: {code}"));
            for lang in [
                Lang::De,
                Lang::Es,
                Lang::Fr,
                Lang::It,
                Lang::Ja,
                Lang::Ko,
                Lang::Pl,
                Lang::PtBr,
                Lang::Ru,
                Lang::Tr,
                Lang::Uk,
                Lang::Vi,
                Lang::ZhHans,
                Lang::ZhHant,
            ] {
                assert_ne!(
                    translate(lang, words),
                    words,
                    "missing desktop translation for {code} in {lang:?}"
                );
            }
            let key = format!("\"ws_refused_{code}\"");
            for (dir, text) in &android_files {
                assert!(
                    text.contains(&key),
                    "missing Android text {key} in {dir}/strings.xml"
                );
            }
        }
        for legacy in [
            "An active Work Grant is required.",
            "An active Work grant is required.",
            "An active second desktop grant is required.",
            "The second desktop changed on the PC, so check its status before continuing.",
        ] {
            let code = code_for(legacy).unwrap_or_else(|| panic!("no code for {legacy}"));
            let words = refusal_words(code).unwrap_or_else(|| panic!("no words for {code}"));
            assert_ne!(translate(Lang::De, words), words, "{legacy}");
        }
        for (dir, text) in &android_files {
            assert!(
                text.contains("\"ws_err_timeout\""),
                "missing Android text ws_err_timeout in {dir}/strings.xml"
            );
        }
        assert_eq!(refusal_words("from_a_newer_pc"), None);
    }
}
