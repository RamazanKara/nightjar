//! What a start that failed tells the player, from the engine's own errors to the sentences in
//! `nightjar_desktop_config::failure_text`. The engine's words go to the log, or under them as a
//! detail where nothing explains the failure.

use super::*;
use nightjar_core::http::{Error as HttpError, LaunchUnanswered};
#[cfg(test)]
use nightjar_desktop_config::failure_text::no_video_text;
use nightjar_desktop_config::failure_text::{
    self as shared, app_did_not_start_text, unreachable_text,
};
pub(super) use nightjar_desktop_config::failure_text::{
    declined_text, guest_stays_out, refused_text,
};

/// A request to the PC that failed before the stream's own connections were made.
pub(super) fn request_text(error: &HttpError) -> String {
    match error {
        HttpError::CertificateMismatch => tr(shared::ANOTHER_PC_ANSWERS).to_owned(),
        HttpError::NotPaired => not_paired_text(),
        HttpError::Status { code, message } => refused_text(*code, message),
        HttpError::Api { error, .. } => shared::with_host_reason(
            tr("The PC could not start this stream.").to_owned(),
            Some(&error.message),
        ),
        HttpError::Io(io) => io
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<LaunchUnanswered>())
            .map_or_else(
                || unreachable_text().to_owned(),
                |unanswered| {
                    trf(
                        "The PC didn’t answer the start within {} seconds. Try again, or check what the PC is doing.",
                        &[&unanswered.seconds],
                    )
                },
            ),
        // An odd answer or a broken secure connection: nothing here explains it, so the detail
        // goes along for whoever helps.
        other => format!(
            "{}\n\n{}",
            app_did_not_start_text(),
            trf("Technical details: {}", &[other])
        ),
    }
}

/// [`shared::stage_failed_text`] for a stage of the engine.
pub(super) fn stage_failed_text(
    stage: Stage,
    code: i32,
    http_port: u16,
    reason: impl FnOnce() -> Option<String>,
) -> String {
    shared::stage_failed_text(stage.name(), code, http_port, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::{Lang, set};
    use std::io::{Error as IoError, ErrorKind};

    /// Nothing the player reads names a stage of the protocol, an OS error or Rust's own words.
    fn plain(text: &str) -> bool {
        !["RTSP", "os error", "handshake", "ENet", "failed ("]
            .iter()
            .any(|word| text.contains(word))
    }

    #[test]
    fn a_pc_that_cannot_be_reached_says_what_to_check() {
        for kind in [
            ErrorKind::TimedOut,
            ErrorKind::ConnectionRefused,
            ErrorKind::HostUnreachable,
        ] {
            let text = request_text(&HttpError::Io(IoError::from(kind)));
            assert!(text.starts_with("Could not connect to the PC."), "{text}");
            assert!(plain(&text), "{text}");
        }
        let name = stage_failed_text(Stage::NameResolution, 110, 47989, || None);
        assert_eq!(name, unreachable_text());
    }

    #[test]
    fn a_stream_the_firewall_blocks_names_the_ports_of_this_pc() {
        let text = stage_failed_text(Stage::ControlStreamStart, -1, 47989, || None);
        assert!(text.contains("A firewall is probably blocking"), "{text}");
        assert!(text.ends_with("\nUDP 47999"), "{text}");
        assert!(plain(&text), "{text}");
        // A PC on another base port listens on ports moved by as much.
        let moved = stage_failed_text(Stage::RtspHandshake, 110, 48989, || None);
        assert!(moved.ends_with("\nTCP 49010\nUDP 49000"), "{moved}");
    }

    #[test]
    fn a_refusal_keeps_the_pcs_own_reason_and_names_no_ports() {
        let refused = stage_failed_text(Stage::RtspHandshake, 503, 47989, || {
            Some("No encoder on this PC can stream HEVC".into())
        });
        assert_eq!(
            refused,
            "The PC could not start this stream.\nThe PC reported: No encoder on this PC can stream HEVC\nCheck the streaming app on the PC (error 503)."
        );
        let blank = stage_failed_text(Stage::RtspHandshake, 503, 47989, || Some(" ".into()));
        assert!(!blank.contains("reported"), "{blank}");
        // Only the handshake asks the PC.
        let video = stage_failed_text(Stage::VideoStreamStart, -1, 47989, || {
            panic!("the PC had no part in this")
        });
        assert!(video.starts_with("Video could not start on this device."));
    }

    #[test]
    fn an_answer_that_cannot_be_used_and_a_local_error_blame_no_firewall() {
        let unusable = nightjar_core::session::error::UNUSABLE_ANSWER;
        for (stage, code) in [
            (Stage::RtspHandshake, unusable),
            (Stage::ControlStreamInit, unusable),
            (Stage::InputStreamStart, 13),
        ] {
            let text = stage_failed_text(stage, code, 47989, || None);
            assert!(text.starts_with("The stream could not start"), "{text}");
            assert!(plain(&text), "{text}");
        }
        let audio = stage_failed_text(Stage::AudioStreamStart, -1, 47989, || None);
        assert!(audio.starts_with("Audio could not start"), "{audio}");
        // The PC gave up on a slow encoder and says so: it was reached.
        let gave_up = stage_failed_text(Stage::RtspHandshake, -1, 47989, || {
            Some("The encoder did not start".into())
        });
        assert!(!gave_up.contains("firewall"), "{gave_up}");
        assert!(gave_up.contains("\nThe PC reported: The encoder did not start\n"));
    }

    #[test]
    fn a_plain_summary_precedes_the_pcs_answer_and_error_code() {
        assert_eq!(
            refused_text(503, " Encoder busy "),
            "The PC could not start this stream.\nThe PC reported: Encoder busy (error 503)"
        );
        assert!(
            refused_text(403, "Device disabled").ends_with(".\nThe PC reported: Device disabled")
        );
        assert!(refused_text(500, "").contains("(error 500)"));
        assert_eq!(
            request_text(&HttpError::CertificateMismatch),
            shared::ANOTHER_PC_ANSWERS
        );
        let unanswered = HttpError::Io(IoError::other(LaunchUnanswered { seconds: 60 }));
        assert!(request_text(&unanswered).contains("within 60 seconds"));
        let odd = request_text(&HttpError::Malformed("no status_code".into()));
        assert!(odd.ends_with("Technical details: no status_code"), "{odd}");
    }

    #[test]
    fn every_failure_is_translated() {
        set(Lang::De);
        let german = [
            request_text(&HttpError::Io(IoError::from(ErrorKind::TimedOut))),
            request_text(&HttpError::Io(IoError::other(LaunchUnanswered {
                seconds: 60,
            }))),
            stage_failed_text(Stage::ControlStreamStart, -1, 47989, || None),
            stage_failed_text(Stage::VideoStreamStart, -1, 47989, || None),
            stage_failed_text(Stage::AudioStreamStart, -1, 47989, || None),
            stage_failed_text(Stage::RtspHandshake, -110, 47989, || None),
            stage_failed_text(Stage::RtspHandshake, 503, 47989, || None),
            refused_text(503, "x"),
            refused_text(403, ""),
            declined_text(),
            no_video_text(47989),
        ];
        set(Lang::En);
        for text in german {
            assert!(
                !["ould not", "The PC", "Ports to"]
                    .iter()
                    .any(|english| text.contains(english)),
                "{text}"
            );
        }
    }
}
