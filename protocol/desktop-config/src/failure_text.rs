//! What a stream that failed or ended tells the player: what happened, and what to do about it. The
//! same sentences as Nightjar Android's (`NvConnectionLaunch.launchFailure`, `GameStatusText`), so
//! the translations are shared. The desktop's stream engine and the webOS app both speak from here;
//! the engine's own words go to the log. Also what makes the Wi-Fi pause in a rhythm, for the stream
//! doctor's card and its report.
//!
//! A page shows a text's first paragraph and keeps the rest under Details
//! ([`nightjar_policy::connect_text::split_failure`]). So that paragraph holds what happened, what
//! the PC said and what to do; ports and whatever only helps a helper come after it.

use nightjar_policy::connect_text::{
    LaunchFailureKind, NoPicture, StartupFailureKind, TerminationTextKey, classify_launch_failure,
    classify_startup_failure, classify_termination, format_error_code, no_picture, with_pc_words,
};
use nightjar_policy::doctor_v2::Platform;
use nightjar_policy::hosts::DEFAULT_HTTP_PORT;
use nightjar_policy::http::{GuestNotice, guest_ended, guest_notice};
use nightjar_policy::recovery::transport_termination;

use crate::strings::{en, tr, trf};

pub const ACCESS_ENDED_TITLE: &str = en("Access ended");
pub const ACCESS_ENDED: &str =
    en("Your access to this PC has ended. Its owner can allow it again.");

/// Something with another certificate at the PC's address: the PC set up again, or a stranger. It
/// never says to pair with whatever answers there.
pub const ANOTHER_PC_ANSWERS: &str = en(
    "Another PC or program answers at this PC’s address. If this PC was set up again, remove it and add it again.",
);

/// The access point leaves its channel every `returns_ms`, for about `pause_ms` at a time
/// (`nightjar_policy::channel_scan`).
pub fn router_scan(returns_ms: u32, pause_ms: u32) -> String {
    trf(
        "About every {} s the Wi-Fi pauses several times, for about {} ms each time. That is usually the router looking at other channels. A fixed Wi-Fi channel in its settings may stop this.",
        &[&(returns_ms.saturating_add(500) / 1_000), &pause_ms],
    )
}

/// What makes this device look for other Wi-Fi networks less often.
pub fn stop_scans(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOs | Platform::Ios => tr(
            "On this device: turn off AirDrop and Handoff while you stream. They use the same Wi-Fi radio.",
        ),
        // Android has its own app and texts.
        Platform::Linux | Platform::Android => tr(
            "On this device: set the router’s BSSID in the Wi-Fi connection’s settings. The system then stops looking for other networks.",
        ),
        Platform::Windows => tr(
            "On this device: lower the Wi-Fi adapter’s Roaming Aggressiveness in Device Manager, and close the list of Wi-Fi networks while you stream.",
        ),
    }
}

/// The ports of the stream's own connections, as moonlight-common-c names them for a stage
/// (`LiGetPortFlagsFromStage`, without the UDP RTSP port only an old host uses), counted from the PC's HTTP port.
fn stage_ports(stage: &str, http_port: u16) -> Vec<String> {
    match stage {
        "RTSP handshake" => ports(http_port, &[("TCP", 48010), ("UDP", 48000)]),
        "control stream establishment" => ports(http_port, &[("UDP", 47999)]),
        _ => Vec::new(),
    }
}

/// `defaults` as a PC with this HTTP port has them: the stream's ports keep their distance to it.
fn ports(http_port: u16, defaults: &[(&str, u16)]) -> Vec<String> {
    defaults
        .iter()
        .filter_map(|(transport, default)| {
            let offset = i32::from(*default) - i32::from(DEFAULT_HTTP_PORT);
            u16::try_from(i32::from(http_port) + offset)
                .ok()
                .map(|port| format!("{transport} {port}"))
        })
        .collect()
}

/// `lead` with the ports a firewall has to let through, one per line.
fn with_ports(lead: &str, ports: &[String]) -> String {
    if ports.is_empty() {
        return lead.to_owned();
    }
    format!(
        "{lead}\n\n{}\n{}",
        tr(
            "Ports to allow in the PC’s firewall, and to forward on the router if you play over the internet:"
        ),
        ports.join("\n")
    )
}

/// `lead`, which blames a firewall, and the way past it.
fn allow_text(lead: &str) -> String {
    let allow = tr("Allow the streaming app in the PC’s firewall, then try again.");
    format!("{lead}\n{allow}")
}

/// `lead`, a failure of the PC's own video, and what helps against most of them.
fn restart_text(lead: &str) -> String {
    let restart =
        tr("Try again. If it keeps happening, restart the PC and update its graphics driver.");
    format!("{lead}\n{restart}")
}

/// What the stream's video and sound come in on.
const MEDIA_PORTS: [(&str, u16); 2] = [("UDP", 47998), ("UDP", 48000)];

/// The stream started and no video packet ever came.
pub fn no_video_text(http_port: u16) -> String {
    with_ports(
        &allow_text(tr(
            "The PC answered, but no video arrived. A firewall is probably blocking the stream.",
        )),
        &ports(http_port, &MEDIA_PORTS),
    )
}

/// Goes with [`no_video_text`] when the start relied on an earlier jumbo packet test. The pass is
/// used up, so the next start tests again.
pub fn jumbo_untested_text() -> &'static str {
    tr(
        "Jumbo frames passed a network test here before, so this start skipped it. Start the stream again and Nightjar tests the network first.",
    )
}

/// The PC did not answer at all.
pub fn unreachable_text() -> &'static str {
    tr(
        "Could not connect to the PC. Check that its streaming app is running, both devices can reach each other, and the PC firewall allows streaming. Then try again.",
    )
}

/// Nothing answered where a PC was just added by its address.
pub fn no_pc_there_text() -> &'static str {
    tr(
        "No PC answered at this address. Check it, and that the PC is on and its streaming app is running.",
    )
}

/// [`no_pc_there_text`] for the PC added on this device. An iPhone or iPad without Local Network
/// access reaches no address on the network and is not told why, so as long as no PC `answered`
/// it, the text names the permission too.
pub fn added_pc_silent_text(ios: bool, answered: bool) -> String {
    let silent = no_pc_there_text();
    if !ios || answered {
        return silent.to_owned();
    }
    let permission = tr(
        "Can’t find a PC. Allow Nightjar in Settings › Privacy & Security › Local Network, and check that this device and the PC are on the same network.",
    );
    format!("{silent}\n\n{permission}")
}

/// The app went to the background and took the stream with it.
pub fn left_app_text() -> &'static str {
    tr("The stream stopped when you left Nightjar. The game is still running on the PC.")
}

pub fn app_did_not_start_text() -> &'static str {
    tr("Could not start the app. Check that it opens on the PC, then try again.")
}

/// The PC answered without starting the app and gave no reason.
pub fn declined_text() -> String {
    app_did_not_start_text().to_owned()
}

/// What the PC told a guest, or a device that asked to join, in the player's language; None when
/// `message` is anything else.
pub fn guest_text(message: &str) -> Option<&'static str> {
    Some(match guest_notice(message)? {
        GuestNotice::Denied => {
            tr("The person playing did not let you in. Ask them, then try again.")
        }
        GuestNotice::Unanswered => tr(
            "Nobody answered your request to join. Ask the person playing to choose Let in on their device, then try again.",
        ),
        GuestNotice::Full => {
            tr("This game has no room for another guest. Try again when someone has left.")
        }
        GuestNotice::GameEnded => {
            tr("The game has ended. You can join again when someone is playing on this PC.")
        }
        GuestNotice::Blocked => tr(
            "The person playing blocked this device from this game. You can ask again when they start another one.",
        ),
        GuestNotice::Removed => {
            tr("The person playing removed you from the game. Ask them before you join again.")
        }
        GuestNotice::TimeEnded => {
            tr("Your time as a guest is over. Ask the person playing to let you in again.")
        }
        GuestNotice::LeaveFirst => {
            tr("You are playing as a guest on this PC. Leave the game first.")
        }
        GuestNotice::NothingToJoin => tr(
            "You can only join a game someone is playing on this PC. Ask them to start one, then select it here.",
        ),
    })
}

/// Why a reconnect ends before it asks the PC to resume: the PC says (`RustHostLastFailure`) that
/// the player or the game ended this guest's place while the connection was lost. Only an
/// `automatic` one ends; a person who presses may ask to join again, as the PC's settings say.
pub fn guest_stays_out(automatic: bool, reason: Option<&str>) -> Option<&'static str> {
    reason
        .filter(|reason| automatic && guest_ended(reason))
        .and_then(guest_text)
}

/// A launch or resume the PC refused with a status `code` and its own `message`.
pub fn refused_text(code: i32, message: &str) -> String {
    launch_refusal(code, message).1
}

/// Keep the reason beside the localized explanation. The launcher must not infer the
/// next action from a translated sentence or from the PC's free-form diagnostics.
pub fn launch_refusal(code: i32, message: &str) -> (LaunchFailureKind, String) {
    let message = message.trim();
    let kind = classify_launch_failure(false, code, message);
    // A guest's refusal is a person's answer: no error number, and no settings of a PC that may
    // be a friend's.
    if message == rubylight_protocol::access::ENDED_REASON {
        return (kind, tr(ACCESS_ENDED).to_owned());
    }
    if let Some(text) = guest_text(message) {
        return (kind, text.to_owned());
    }
    let text = match kind {
        LaunchFailureKind::PermissionDenied { has_reason } => {
            let denied = tr(
                "The PC didn’t allow this device to start the stream. Check this device’s permissions on the PC.",
            );
            if has_reason {
                with_pc_words(denied, &trf("The PC reported: {}", &[&message]))
            } else {
                denied.to_owned()
            }
        }
        LaunchFailureKind::HostMessage { .. } => with_pc_words(
            tr("The PC could not start this stream."),
            &trf("The PC reported: {} (error {})", &[&message, &code]),
        ),
        // Its own button reads the library again; the PC's words only repeat it.
        LaunchFailureKind::AppMissing => format!(
            "{}\n\n{}",
            tr("This game is no longer in the PC’s library."),
            trf("The PC reported: {} (error {})", &[&message, &code]),
        ),
        LaunchFailureKind::HostError { code } => host_error_text(code),
        LaunchFailureKind::LocalOverride => app_did_not_start_text().to_owned(),
    };
    (kind, text)
}

fn host_error_text(code: i32) -> String {
    format!(
        "{}\n{}",
        tr("The PC could not start this stream."),
        trf("Check the streaming app on the PC (error {}).", &[&code]),
    )
}

fn not_started_text(code: i32) -> String {
    format!(
        "{}\n{}",
        tr("The stream could not start."),
        trf(
            "Check that Nightjar and the PC’s streaming app are up to date (error {}).",
            &[&format_error_code(code)],
        ),
    )
}

/// A `stage` of the stream's own start (`Stage::name` of the engine) that failed with `code`, on a PC whose HTTP port is
/// `http_port`. `reason` asks the PC why it refused the stream; a failure it had no part in does
/// not ask.
pub fn stage_failed_text(
    stage: &str,
    code: i32,
    http_port: u16,
    reason: impl FnOnce() -> Option<String>,
) -> String {
    let reason = nightjar_policy::launch::refused_in_handshake(Some(stage))
        .then(reason)
        .flatten()
        .filter(|reason| !reason.trim().is_empty());
    let body = match classify_startup_failure(false, Some(stage), false, code) {
        StartupFailureKind::ConnectionFailed => unreachable_text().to_owned(),
        // A PC that says why it gave up was reached: the ports are open.
        StartupFailureKind::StreamBlocked if reason.is_some() => not_started_text(code),
        StartupFailureKind::StreamBlocked => with_ports(
            &allow_text(tr(
                "The PC answered, but the stream could not connect to it. A firewall is probably blocking the stream.",
            )),
            &stage_ports(stage, http_port),
        ),
        StartupFailureKind::VideoStart => tr("Video could not start on this device.").to_owned(),
        StartupFailureKind::AudioStart => {
            tr("Audio could not start on this device. Check its sound output, then try again.")
                .to_owned()
        }
        StartupFailureKind::HostError(code) => host_error_text(code),
        StartupFailureKind::NotStarted(code) => not_started_text(code),
        // This device's decoder failures and connection messages have their own notices here.
        StartupFailureKind::DecoderFailure | StartupFailureKind::ConnectionMessage => {
            unreachable_text().to_owned()
        }
    };
    with_host_reason(body, reason.as_deref())
}

/// Why a running stream ended, by the engine's code; `None` when it ended as asked. `http_port`: the PC's.
pub fn termination_text(code: i32, http_port: u16) -> Option<String> {
    // nightjar-core reports a lost connection with DISCONNECTED (-1, also passed as FAILED) or
    // this device's own socket error, while the shared classifier's Disconnected case is -105:
    // read those here, or a real disconnect is called an error of the PC's.
    if transport_termination(code) {
        return Some(en("The connection to the PC was lost.").into());
    }
    Some(match classify_termination(code) {
        TerminationTextKey::Graceful => return None,
        TerminationTextKey::NoVideoTraffic => {
            no_video_text(http_port)
        }
        TerminationTextKey::NoVideoFrame => {
            let gaps = tr("The network loses data. Connect this device or the PC by cable, or move closer to the router.");
            format!("{}\n{gaps}", tr("No complete picture arrived from the PC."))
        }
        TerminationTextKey::UnexpectedEarly => {
            en("The PC ended the stream before the first picture. The game may have closed; start it again.").into()
        }
        TerminationTextKey::ProtectedContent => en("The PC is showing protected video, which can’t be streamed. Close it on the PC, then start the stream again.").into(),
        TerminationTextKey::FrameConversion => {
            restart_text(tr("The PC couldn’t prepare the video."))
        }
        TerminationTextKey::HostGone | TerminationTextKey::Disconnected => {
            // Android has no disconnected case and falls back to its generic text with the
            // code; desktop keeps the explicit words (the follow-up is Android's case).
            en("The connection to the PC was lost.").into()
        }
        TerminationTextKey::VulkanRenderer => {
            // The renderer's own failure reason is not in this code-only text's reach on
            // desktop (Android reads it from its renderer); the code itself is.
            let other = format_error_code(code);
            format!("{}\n\n{}", tr("Nightjar couldn’t show the video on this device."), trf("Video display error ({}).", &[&other]))
        }
        TerminationTextKey::Decoder => {
            let other = format_error_code(code);
            format!("{}\n\n{}", tr("Nightjar couldn’t show the video on this device."), trf("Video decoding error ({}).", &[&other]))
        }
        TerminationTextKey::Unexpected(_) => {
            let other = format_error_code(code);
            format!("{}\n{}", tr("The PC ended the stream unexpectedly."), trf("Check the streaming app on the PC ({}).", &[&other]))
        }
    })
}

/// [`termination_text`] for a stream whose PC was asked why it ended: `reason` is empty when
/// nothing went wrong there, and `None` when no answer came. `no_picture_yet`: the stream never
/// showed a picture, on a PC that keeps why a stream failed (`Some(true)`) or one that can't say
/// (`Some(false)`).
pub fn end_text(
    code: i32,
    http_port: u16,
    no_picture_yet: Option<bool>,
    reason: Option<&str>,
) -> Option<String> {
    let why = no_picture_yet.and_then(|keeps_why| no_picture(code, keeps_why, reason));
    let body = match why {
        Some(NoPicture::Blocked) => {
            let lead = tr("The PC answered, but a firewall or router is blocking the stream.");
            let blocked = with_ports(&allow_text(lead), &ports(http_port, &MEDIA_PORTS));
            let said = trf("The PC reported: {}", &[&reason.unwrap_or_default()]);
            return Some(format!("{blocked}\n\n{said}"));
        }
        Some(NoPicture::PcFailed) => restart_text(tr("The PC could not send a picture.")),
        Some(NoPicture::Lost) => format!(
            "{}\n{}",
            tr("The PC reports no error, but no picture arrives here."),
            tr(
                "A VPN or the router may be blocking it. Try without the VPN, or on another network."
            ),
        ),
        Some(NoPicture::NoAnswer) => format!(
            "{}\n{}",
            tr("The PC did not answer in time."),
            tr("Check that the PC is awake, connected and running its streaming app."),
        ),
        None => tr(&termination_text(code, http_port)?).to_owned(),
    };
    Some(with_host_reason(body, reason))
}

/// The end-of-stream text with the PC's own reason for the failure, when it gave one
/// ([`with_pc_words`]). A guest whose place ended reads that alone: nothing failed.
pub fn with_host_reason(body: String, reason: Option<&str>) -> String {
    if let Some(text) = reason.and_then(guest_text) {
        return text.to_owned();
    }
    match reason.filter(|reason| !reason.is_empty()) {
        Some(reason) => with_pc_words(&body, &trf("The PC reported: {}", &[&reason])),
        None => body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::connect_text::UNUSABLE_ANSWER;

    #[test]
    fn a_guest_reads_what_a_person_decided_and_no_advice_about_the_pcs_settings() {
        for (code, words, said) in [
            (403, "The player did not let you join", "did not let you in"),
            (408, "Nobody answered your request to join", "Let in"),
            (409, "The game ended before you could join", "has ended"),
            (
                409,
                "You are playing as a guest on this PC. Leave the game first.",
                "Leave the game first",
            ),
            (
                409,
                "You can only join a game someone is playing on this PC",
                "Ask them to start one",
            ),
        ] {
            let text = refused_text(code, words);
            assert!(text.contains(said), "{text}");
            assert!(!text.contains("web UI"), "{text}");
            assert!(!text.contains(&code.to_string()), "{text}");
        }
        let ended = with_host_reason(
            "The PC ended the stream with an error (0x80004005).".into(),
            Some("The player removed you from the game"),
        );
        assert!(
            ended.starts_with("The person playing removed you"),
            "{ended}"
        );
        assert!(!ended.contains("0x"), "{ended}");
    }

    #[test]
    fn only_a_person_brings_a_removed_guest_back() {
        let removed = Some("The player removed you from the game");
        let text = guest_stays_out(true, removed).expect("a reconnect ends");
        assert!(text.starts_with("The person playing removed you"), "{text}");
        for ended in [
            "The player does not let you join this game",
            "Your time as a guest in this game ended",
            "The game you joined ended",
        ] {
            assert!(guest_stays_out(true, Some(ended)).is_some(), "{ended}");
        }
        assert_eq!(guest_stays_out(false, removed), None);
        // Anything else is no reason to stay out, a lost connection least of all.
        for other in [
            None,
            Some(""),
            Some(rubylight_protocol::control::DEVICE_LOST),
            Some("Encoder failed"),
        ] {
            assert_eq!(guest_stays_out(true, other), None, "{other:?}");
        }
    }

    #[test]
    fn a_missing_game_names_the_problem_before_the_diagnostics() {
        let (kind, missing) = launch_refusal(404, "application not found");
        assert_eq!(kind, LaunchFailureKind::AppMissing);
        let (summary, detail) = missing.split_once("\n\n").unwrap();
        assert_eq!(summary, "This game is no longer in the PC’s library.");
        assert!(detail.contains("404") && detail.contains("application not found"));
    }

    #[test]
    fn any_other_refusal_keeps_its_advice_and_the_pcs_words() {
        // The PC names the switch that is off: a device paired later may only watch on some PCs.
        let denied = refused_text(401, "Turn on Launch apps for this device.");
        let denied = shown(&denied);
        assert!(denied.contains("permissions on the PC") && denied.contains("Turn on Launch apps"));
        let ended = with_host_reason("It ended.".into(), Some("Encoder failed"));
        assert!(ended.starts_with("It ended.") && ended.contains("Encoder failed"));
    }

    /// What a page shows before anyone opens Details.
    fn shown(text: &str) -> &str {
        text.split("\n\n").next().unwrap()
    }

    const ENDED: i32 = 0x8000_4005_u32 as i32;

    #[test]
    fn a_failure_shows_what_to_do_and_keeps_ports_and_reports_for_later() {
        let firewall = no_video_text(47989);
        assert!(
            shown(&firewall).contains("Allow the streaming app"),
            "{firewall}"
        );
        assert!(!shown(&firewall).contains("47998"), "{firewall}");
        let blocked = stage_failed_text("RTSP handshake", 110, 47989, || None);
        assert!(
            shown(&blocked).contains("Allow the streaming app"),
            "{blocked}"
        );
        assert!(!shown(&blocked).contains("48010"), "{blocked}");
        for (text, advice) in [
            (refused_text(500, ""), "Check the streaming app"),
            (refused_text(503, "Encoder busy"), "Encoder busy"),
            (
                stage_failed_text("RTSP handshake", 503, 47989, || None),
                "Check the streaming app",
            ),
            (
                stage_failed_text("RTSP handshake", UNUSABLE_ANSWER, 47989, || None),
                "up to date",
            ),
            (
                termination_text(ENDED, 47989).unwrap(),
                "Check the streaming app",
            ),
            (termination_text(-101, 47989).unwrap(), "by cable"),
            (termination_text(-104, 47989).unwrap(), "graphics driver"),
        ] {
            assert!(shown(&text).contains(advice), "{text}");
        }
        // A whole report of the PC's stays out of the way.
        let report = refused_text(503, &"a long line of the log. ".repeat(20));
        assert_eq!(shown(&report), "The PC could not start this stream.");
    }

    #[test]
    fn the_pcs_reason_stands_before_what_to_do() {
        let said = Some("the encoder kept failing");
        let text = end_text(ENDED, 47989, None, said).unwrap();
        assert_eq!(
            text,
            "The PC ended the stream unexpectedly.\nThe PC reported: the encoder kept failing\nCheck the streaming app on the PC (0x80004005)."
        );
        assert_eq!(end_text(0, 47989, None, None), None, "ended as asked");
    }

    #[test]
    fn a_stream_without_a_picture_says_why_as_far_as_the_pc_knows() {
        let ports = "UDP 47998\nUDP 48000";
        // The PC never heard this device: a firewall, whoever of the two gave up first.
        let deaf = Some(rubylight_protocol::control::VIDEO_PING_LOST);
        for code in [-100, ENDED] {
            let text = end_text(code, 47989, Some(true), deaf).unwrap();
            assert!(shown(&text).contains("a firewall or router is"), "{text}");
            assert!(shown(&text).contains("Allow the streaming app"), "{text}");
            assert!(!shown(&text).contains("ping"), "{text}");
            assert!(text.contains(ports), "{text}");
        }
        // It says what went wrong there: no firewall, no ports.
        let failed = end_text(-100, 47989, Some(true), Some("the capture failed")).unwrap();
        assert!(
            shown(&failed).starts_with(
                "The PC could not send a picture.\nThe PC reported: the capture failed\nTry again."
            ),
            "{failed}"
        );
        assert!(!failed.contains("firewall"), "{failed}");
        // It would say so, and says nothing: its firewall let this device through.
        let lost = end_text(-100, 47989, Some(true), Some("")).unwrap();
        assert!(shown(&lost).contains("VPN"), "{lost}");
        assert!(!lost.contains("firewall"), "{lost}");
        assert!(!lost.contains("The PC reported"), "{lost}");
        // It went to sleep or lost its network meanwhile, so it reports nothing at all.
        let gone = end_text(-100, 47989, Some(true), None).unwrap();
        assert_eq!(
            gone,
            "The PC did not answer in time.\nCheck that the PC is awake, connected and running its streaming app."
        );
        // Any other PC, as before.
        let unknown = end_text(-100, 47989, Some(false), None).unwrap();
        assert_eq!(unknown, no_video_text(47989));
        // After a picture the same words are a lost connection's, not a firewall's.
        let later = end_text(ENDED, 47989, None, deaf).unwrap();
        assert!(!later.contains("firewall"), "{later}");
    }
}
