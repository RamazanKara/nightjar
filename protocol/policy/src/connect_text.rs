//! Pure connection-stage, termination, startup-failure, and launch-failure
//! classifications shared between Desktop (`desktop-media`) and Android (`nightjar-android`).
//!
//! Functions return typed enums/keys so each frontend renders its own localized
//! strings (`en`/`tr`/`trf` on Desktop, `R.string.*` on Android).

use rubylight_protocol::control::VIDEO_PING_LOST;
use serde::{Deserialize, Serialize};

use crate::full_chroma::PACKED_444_REFUSED;
use crate::launch::CLIENT_ERROR_DECODER;
use crate::recovery::transport_termination;

/// Connection stage label key, unifying Desktop's `stage_text` and Android's
/// `GameConnection.stageText`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StageKey {
    FindingPc,
    SettingUpStream,
    StartingStream,
    StartingVideo,
    StartingAudio,
    ConnectingInput,
    StartingApp,
}

impl StageKey {
    /// Stable wire tag for JNI/JSON consumers.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FindingPc => "finding_pc",
            Self::SettingUpStream => "setting_up_stream",
            Self::StartingStream => "starting_stream",
            Self::StartingVideo => "starting_video",
            Self::StartingAudio => "starting_audio",
            Self::ConnectingInput => "connecting_input",
            Self::StartingApp => "starting_app",
        }
    }
}

/// Maps a protocol stage name (from `Stage::name()` or `LiGetStageName`) to its [`StageKey`].
/// Unknown or empty names fall back to [`StageKey::StartingApp`].
pub fn stage_key_from_name(name: Option<&str>) -> StageKey {
    let Some(name) = name else {
        return StageKey::StartingApp;
    };
    match name.trim().to_ascii_lowercase().as_str() {
        "platform initialization" | "name resolution" => StageKey::FindingPc,
        "audio stream initialization" | "rtsp handshake" => StageKey::SettingUpStream,
        "control stream initialization" | "control stream establishment" => {
            StageKey::StartingStream
        }
        "video stream initialization" | "video stream establishment" => StageKey::StartingVideo,
        "audio stream establishment" => StageKey::StartingAudio,
        "input stream initialization" | "input stream establishment" => StageKey::ConnectingInput,
        _ => StageKey::StartingApp,
    }
}

/// Termination reason codes shared across `nightjar-core::session::error` and `MoonBridge`.
pub const GRACEFUL_TERMINATION: i32 = 0;
pub const NO_VIDEO_TRAFFIC: i32 = -100;
pub const NO_VIDEO_FRAME: i32 = -101;
pub const UNEXPECTED_EARLY: i32 = -102;
pub const PROTECTED_CONTENT: i32 = -103;
pub const FRAME_CONVERSION: i32 = -104;
pub const DISCONNECTED: i32 = -105;
pub const VULKAN_RENDERER_FAILED: i32 = -106;
pub const HOST_GONE: i32 = -108;
/// A start code: the PC answered, but with something the engine cannot use.
pub const UNUSABLE_ANSWER: i32 = -110;

/// Typed key for stream termination messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TerminationTextKey {
    Graceful,
    NoVideoTraffic,
    NoVideoFrame,
    UnexpectedEarly,
    ProtectedContent,
    FrameConversion,
    VulkanRenderer,
    Decoder,
    HostGone,
    Disconnected,
    Unexpected(i32),
}

impl TerminationTextKey {
    /// Stable wire tag for JNI/JSON consumers.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Graceful => "graceful",
            Self::NoVideoTraffic => "no_video_traffic",
            Self::NoVideoFrame => "no_video_frame",
            Self::UnexpectedEarly => "unexpected_early",
            Self::ProtectedContent => "protected_content",
            Self::FrameConversion => "frame_conversion",
            Self::VulkanRenderer => "vulkan_renderer",
            Self::Decoder => "decoder",
            Self::HostGone => "host_gone",
            Self::Disconnected => "disconnected",
            Self::Unexpected(_) => "unexpected",
        }
    }
}

/// Classifies a stream termination code into a [`TerminationTextKey`].
/// Note that on Android `-106` is `CLIENT_ERROR_VULKAN_RENDERER` (distinct from
/// `PACKED_444_REFUSED` which is `-106` in `full_chroma` during startup/stage failure,
/// never as a post-start termination code).
pub const fn classify_termination(code: i32) -> TerminationTextKey {
    match code {
        GRACEFUL_TERMINATION => TerminationTextKey::Graceful,
        NO_VIDEO_TRAFFIC => TerminationTextKey::NoVideoTraffic,
        NO_VIDEO_FRAME => TerminationTextKey::NoVideoFrame,
        UNEXPECTED_EARLY => TerminationTextKey::UnexpectedEarly,
        PROTECTED_CONTENT => TerminationTextKey::ProtectedContent,
        FRAME_CONVERSION => TerminationTextKey::FrameConversion,
        VULKAN_RENDERER_FAILED => TerminationTextKey::VulkanRenderer,
        CLIENT_ERROR_DECODER => TerminationTextKey::Decoder,
        HOST_GONE => TerminationTextKey::HostGone,
        // The reconnect that follows a session switch gave up: the PC is simply not there any more.
        DISCONNECTED | crate::recovery::SESSION_SWITCH => TerminationTextKey::Disconnected,
        other => TerminationTextKey::Unexpected(other),
    }
}

/// Why a stream ended without a single picture, where the PC's words say more than the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoPicture {
    /// The PC was reached, but never heard this device's stream: a firewall or a router is in the
    /// way to the PC.
    Blocked,
    /// The PC says what went wrong there.
    PcFailed,
    /// The PC would say so if anything went wrong there, and it doesn't: the picture got lost on
    /// the way here.
    Lost,
    /// The PC would say so, but it did not answer: it is off or asleep by now, or its network is
    /// gone.
    NoAnswer,
}

impl NoPicture {
    /// Stable wire tag for JNI consumers.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::PcFailed => "pc_failed",
            Self::Lost => "lost",
            Self::NoAnswer => "no_answer",
        }
    }
}

/// What to tell about a stream that ended with `code` and never showed a picture; `None` when
/// [`classify_termination`] says it best. `keeps_why`: whether the PC keeps why a stream failed at
/// all. `said`: what it answered then, empty when nothing went wrong there and `None` when no
/// answer came.
pub fn no_picture(code: i32, keeps_why: bool, said: Option<&str>) -> Option<NoPicture> {
    if transport_termination(code) {
        return None;
    }
    match (classify_termination(code), said.map(str::trim)) {
        (_, Some(VIDEO_PING_LOST)) => Some(NoPicture::Blocked),
        (TerminationTextKey::NoVideoTraffic, None) if keeps_why => Some(NoPicture::NoAnswer),
        (TerminationTextKey::NoVideoTraffic, Some("")) if keeps_why => Some(NoPicture::Lost),
        (_, None | Some("")) => None,
        (
            TerminationTextKey::NoVideoTraffic
            | TerminationTextKey::NoVideoFrame
            | TerminationTextKey::UnexpectedEarly
            | TerminationTextKey::Unexpected(_),
            Some(_),
        ) => Some(NoPicture::PcFailed),
        _ => None,
    }
}

/// As much as a page has room for beside its button, on a phone too.
const PAGE: usize = 360;
/// A PC's words that are no longer a reason but a report.
const REPORT: usize = 240;

/// What a page shows of a failure at once, and what waits under Details. The first paragraph says
/// what happened and what to do; ports, codes and reports come after a blank line. A PC may send a
/// whole page in one paragraph: then its first sentence stands alone, without breaking a version
/// number, address or URL at a dot.
pub fn split_failure(text: &str) -> (&str, &str) {
    let text = text.trim();
    let paragraph = text.find("\n\n").unwrap_or(text.len());
    let end = if text[..paragraph].chars().count() <= PAGE {
        paragraph
    } else {
        let sentence = text.char_indices().find_map(|(i, c)| {
            let end = i + c.len_utf8();
            match c {
                '\n' | '。' | '！' | '？' => Some(end),
                '.' | '!' | '?' if text[end..].starts_with(char::is_whitespace) => Some(end),
                _ => None,
            }
        });
        sentence.unwrap_or(paragraph)
    };
    let (lead, rest) = text.split_at(end);
    (lead.trim_end(), rest.trim_start())
}

/// `text` with what the PC `said`: between what happened, its first line, and what to do. A whole
/// report of the PC's waits under Details ([`split_failure`]).
pub fn with_pc_words(text: &str, said: &str) -> String {
    if said.contains('\n') || said.chars().count() > REPORT {
        return format!("{text}\n\n{said}");
    }
    match text.split_once('\n') {
        Some((happened, advice)) => format!("{happened}\n{said}\n{advice}"),
        None => format!("{text}\n{said}"),
    }
}

/// Whether `code` is an HRESULT-style large error code formatted in hex (`0x...`).
pub const fn is_hex_error_code(code: i32) -> bool {
    code.unsigned_abs() > 1000
}

/// Formats an error code as decimal or `0x...` hex (`Game.errorCodeText` parity).
pub fn format_error_code(code: i32) -> String {
    if is_hex_error_code(code) {
        format!("0x{:x}", code as u32)
    } else {
        code.to_string()
    }
}

/// Whether a failed stage represents a local video decoder failure rather than a network/host
/// issue (`Game.isDecoderStageFailure`).
pub fn is_decoder_stage_failure(has_decoder_failure: bool, stage: Option<&str>) -> bool {
    has_decoder_failure && stage.is_some_and(|s| s.to_ascii_lowercase().contains("video"))
}

/// Classification of startup failures (`Game.startupFailureText`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StartupFailureKind {
    DecoderFailure,
    ConnectionMessage,
    /// The PC could not be reached at all.
    ConnectionFailed,
    HostError(i32),
    /// The PC answered the launch, but the stream's own connection to it timed out or was cut:
    /// most often a firewall.
    StreamBlocked,
    /// This device could not start its video, and recorded no decoder failure that says why.
    VideoStart,
    /// This device could not start its audio.
    AudioStart,
    /// Neither the PC's error nor a blocked connection: an answer the engine cannot use, or an
    /// error of this device's own.
    NotStarted(i32),
}

/// Classifies a stage failure into [`StartupFailureKind`]. A timeout or socket error is this
/// device's own finding, never an answer from the PC: only a refused launch (`stage` is no stage
/// of the engine then) and a status in the RTSP handshake are the PC's errors.
pub fn classify_startup_failure(
    has_decoder_failure: bool,
    stage: Option<&str>,
    has_connection_error_message: bool,
    error_code: i32,
) -> StartupFailureKind {
    if is_decoder_stage_failure(has_decoder_failure, stage) {
        StartupFailureKind::DecoderFailure
    } else if has_connection_error_message {
        StartupFailureKind::ConnectionMessage
    } else if error_code == 0 {
        StartupFailureKind::ConnectionFailed
    } else {
        match stage_key_from_name(stage) {
            StageKey::StartingApp => StartupFailureKind::HostError(error_code),
            StageKey::FindingPc => StartupFailureKind::ConnectionFailed,
            StageKey::StartingVideo => StartupFailureKind::VideoStart,
            StageKey::StartingAudio => StartupFailureKind::AudioStart,
            _ if transport_termination(error_code) => StartupFailureKind::StreamBlocked,
            StageKey::SettingUpStream if (200..1000).contains(&error_code) => {
                StartupFailureKind::HostError(error_code)
            }
            _ => StartupFailureKind::NotStarted(error_code),
        }
    }
}

/// Classification of HTTP/local launch errors (`NvConnection.launchFailureMessage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LaunchFailureKind {
    LocalOverride,
    PermissionDenied { has_reason: bool },
    HostMessage { code: i32 },
    HostError { code: i32 },
    AppMissing,
}

/// Classifies a launch HTTP error into [`LaunchFailureKind`].
pub fn classify_launch_failure(
    is_local: bool,
    code: i32,
    trimmed_reason: &str,
) -> LaunchFailureKind {
    if is_local {
        return LaunchFailureKind::LocalOverride;
    }
    let has_reason = !trimmed_reason.trim().is_empty();
    if code == 401 || code == 403 {
        LaunchFailureKind::PermissionDenied { has_reason }
    } else if code == 404
        && trimmed_reason
            .trim()
            .eq_ignore_ascii_case("application not found")
    {
        // Only a missing game warrants returning to the library. An older PC can
        // also send a 404 for an endpoint it doesn't implement.
        LaunchFailureKind::AppMissing
    } else if has_reason {
        LaunchFailureKind::HostMessage { code }
    } else {
        LaunchFailureKind::HostError { code }
    }
}

/// Whether `error_code` is a packed 4:4:4 refusal at stage failure (`-106`).
pub const fn is_packed_444_refused(error_code: i32) -> bool {
    error_code == PACKED_444_REFUSED
}

/// Plain-word cause for a retryable HTTP I/O failure (`desktop-media` `http_cause`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HttpCauseKey {
    TimedOut,
    ConnectionRefused,
    ConnectionLost,
}

/// Plain-word cause for a failed start stage (`desktop-media` `start_cause`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StartCauseKey {
    DidNotFinish,
}

/// Classifies a start stage failure cause; Finding the PC (`Platform initialization` /
/// `Name resolution`) returns `None` so the give-up shows the generic unreachable message.
pub fn classify_start_cause(stage_name: &str) -> Option<StartCauseKey> {
    match stage_key_from_name(Some(stage_name)) {
        StageKey::FindingPc => None,
        _ => Some(StartCauseKey::DidNotFinish),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_names_map_to_expected_keys() {
        assert_eq!(
            stage_key_from_name(Some("name resolution")),
            StageKey::FindingPc
        );
        assert_eq!(
            stage_key_from_name(Some("Platform initialization")),
            StageKey::FindingPc
        );
        assert_eq!(
            stage_key_from_name(Some("RTSP handshake")),
            StageKey::SettingUpStream
        );
        assert_eq!(
            stage_key_from_name(Some("Audio stream initialization")),
            StageKey::SettingUpStream
        );
        assert_eq!(
            stage_key_from_name(Some("Control stream establishment")),
            StageKey::StartingStream
        );
        assert_eq!(
            stage_key_from_name(Some("video stream initialization")),
            StageKey::StartingVideo
        );
        assert_eq!(
            stage_key_from_name(Some("audio stream establishment")),
            StageKey::StartingAudio
        );
        assert_eq!(
            stage_key_from_name(Some("input stream establishment")),
            StageKey::ConnectingInput
        );
        assert_eq!(stage_key_from_name(Some("Celeste")), StageKey::StartingApp);
        assert_eq!(stage_key_from_name(None), StageKey::StartingApp);
    }

    #[test]
    fn termination_codes_classify_correctly() {
        assert_eq!(classify_termination(0), TerminationTextKey::Graceful);
        assert_eq!(
            classify_termination(-100),
            TerminationTextKey::NoVideoTraffic
        );
        assert_eq!(classify_termination(-101), TerminationTextKey::NoVideoFrame);
        assert_eq!(
            classify_termination(-102),
            TerminationTextKey::UnexpectedEarly
        );
        assert_eq!(
            classify_termination(-103),
            TerminationTextKey::ProtectedContent
        );
        assert_eq!(
            classify_termination(-104),
            TerminationTextKey::FrameConversion
        );
        assert_eq!(classify_termination(-105), TerminationTextKey::Disconnected);
        assert_eq!(
            classify_termination(-106),
            TerminationTextKey::VulkanRenderer
        );
        assert_eq!(classify_termination(-107), TerminationTextKey::Decoder);
        assert_eq!(classify_termination(-108), TerminationTextKey::HostGone);
        assert_eq!(
            classify_termination(503),
            TerminationTextKey::Unexpected(503)
        );
    }

    #[test]
    fn a_stream_without_a_picture_is_explained_by_what_the_pc_says() {
        const ENDED: i32 = 0x8000_4005_u32 as i32;
        let capture = Some("the picture did not arrive within 12 seconds");
        // The PC never heard this device, whoever of the two noticed first.
        for code in [NO_VIDEO_TRAFFIC, NO_VIDEO_FRAME, ENDED] {
            assert_eq!(
                no_picture(code, true, Some(VIDEO_PING_LOST)),
                Some(NoPicture::Blocked)
            );
        }
        for code in [NO_VIDEO_TRAFFIC, UNEXPECTED_EARLY, ENDED] {
            assert_eq!(no_picture(code, true, capture), Some(NoPicture::PcFailed));
        }
        // A PC that keeps why and has nothing to say sent its picture, one that is not there any
        // more is no such PC, and any other can't say.
        for (said, why) in [
            (None, NoPicture::NoAnswer),
            (Some(""), NoPicture::Lost),
            (Some("  "), NoPicture::Lost),
        ] {
            assert_eq!(no_picture(NO_VIDEO_TRAFFIC, true, said), Some(why));
            assert_eq!(no_picture(NO_VIDEO_TRAFFIC, false, said), None);
            assert_eq!(no_picture(ENDED, true, said), None);
        }
        // These say what happened and what to do by themselves.
        for code in [
            PROTECTED_CONTENT,
            FRAME_CONVERSION,
            CLIENT_ERROR_DECODER,
            -1,
        ] {
            assert_eq!(no_picture(code, true, capture), None, "{code}");
        }
    }

    #[test]
    fn a_failure_shows_its_first_paragraph_and_keeps_the_rest_for_later() {
        for whole in [
            "PIN rejected. Start pairing again and enter the new PIN on the PC.",
            "The PC could not start this stream.\nThe PC reported: Encoder busy (error 503)",
            "接続できません。もう一度お試しください。",
        ] {
            assert_eq!(split_failure(whole), (whole, ""));
        }
        assert_eq!(
            split_failure("No reply. Check the PC.\n\nUDP 47998\n\nError 43\n"),
            ("No reply. Check the PC.", "UDP 47998\n\nError 43")
        );
        // A PC that sends a page of text: one sentence, and no address torn apart.
        let more = "Something else went wrong as well. ".repeat(20);
        let page = format!("PC 127.0.0.1 did not reply. {more}");
        assert_eq!(split_failure(&page).0, "PC 127.0.0.1 did not reply.");
        let page = format!("接続できません。{}", "詳細です。".repeat(90));
        assert_eq!(split_failure(&page).0, "接続できません。");
        assert_eq!(split_failure("  "), ("", ""));
    }

    #[test]
    fn the_pcs_words_stand_between_what_happened_and_what_to_do() {
        let said = "The PC reported: no encoder";
        assert_eq!(
            with_pc_words("It ended.\nCheck the PC.\n\nUDP 47998", said),
            format!("It ended.\n{said}\nCheck the PC.\n\nUDP 47998")
        );
        assert_eq!(
            with_pc_words("It ended.", said),
            format!("It ended.\n{said}")
        );
        for report in ["line one\nline two", &"a long line of the log. ".repeat(20)] {
            let told = with_pc_words("It ended.\nCheck the PC.", report);
            let shown = ("It ended.\nCheck the PC.", report.trim_end());
            assert_eq!(split_failure(&told), shown);
        }
    }

    #[test]
    fn hex_error_formatting_matches_android() {
        assert!(!is_hex_error_code(-100));
        assert!(!is_hex_error_code(1000));
        assert!(is_hex_error_code(1001));
        assert!(is_hex_error_code(0x8000_4005_u32 as i32));
        assert_eq!(format_error_code(-105), "-105");
        assert_eq!(format_error_code(0x8000_4005_u32 as i32), "0x80004005");
    }

    #[test]
    fn launch_and_startup_failures_classify_deterministically() {
        assert_eq!(
            classify_launch_failure(true, 408, "ignored"),
            LaunchFailureKind::LocalOverride
        );
        assert_eq!(
            classify_launch_failure(false, 403, "Device disabled"),
            LaunchFailureKind::PermissionDenied { has_reason: true }
        );
        assert_eq!(
            classify_launch_failure(false, 401, "  "),
            LaunchFailureKind::PermissionDenied { has_reason: false }
        );
        assert_eq!(
            classify_launch_failure(false, 404, "application not found"),
            LaunchFailureKind::AppMissing
        );
        assert_eq!(
            classify_launch_failure(false, 404, "Endpoint not found"),
            LaunchFailureKind::HostMessage { code: 404 }
        );
        assert_eq!(
            classify_launch_failure(false, 503, "Encoder failed"),
            LaunchFailureKind::HostMessage { code: 503 }
        );
        assert_eq!(
            classify_launch_failure(false, 500, "   "),
            LaunchFailureKind::HostError { code: 500 }
        );

        assert_eq!(
            classify_startup_failure(true, Some("Video stream initialization"), true, 500),
            StartupFailureKind::DecoderFailure
        );
        assert_eq!(
            classify_startup_failure(true, Some("RTSP handshake"), true, 500),
            StartupFailureKind::ConnectionMessage
        );
        assert_eq!(
            classify_startup_failure(false, Some("RTSP handshake"), false, 0),
            StartupFailureKind::ConnectionFailed
        );
        assert_eq!(
            classify_startup_failure(false, Some("RTSP handshake"), false, 400),
            StartupFailureKind::HostError(400)
        );
    }

    #[test]
    fn a_timeout_or_socket_error_is_not_called_the_pcs_error() {
        // A lost connection without an errno, and Linux's and Windows' timeouts and refusals.
        for code in [-1, 110, 111, 113, 10060, 10061] {
            for stage in ["RTSP handshake", "control stream establishment"] {
                assert_eq!(
                    classify_startup_failure(false, Some(stage), false, code),
                    StartupFailureKind::StreamBlocked,
                    "{stage} {code}"
                );
            }
            assert_eq!(
                classify_startup_failure(false, Some("name resolution"), false, code),
                StartupFailureKind::ConnectionFailed
            );
            assert_eq!(
                classify_startup_failure(false, Some("video stream establishment"), false, code),
                StartupFailureKind::VideoStart
            );
        }
        assert_eq!(
            classify_startup_failure(false, Some("RTSP handshake"), false, 503),
            StartupFailureKind::HostError(503)
        );
        // A refused launch has the game's name for a stage, whatever the game is called.
        assert_eq!(
            classify_startup_failure(false, Some("Video Game"), false, 503),
            StartupFailureKind::HostError(503)
        );
    }

    #[test]
    fn a_session_switch_has_a_code_of_its_own_and_reads_as_a_lost_connection() {
        use crate::recovery::SESSION_SWITCH;
        for taken in [
            CLIENT_ERROR_DECODER,
            HOST_GONE,
            PACKED_444_REFUSED,
            UNUSABLE_ANSWER,
        ] {
            assert_ne!(SESSION_SWITCH, taken);
        }
        assert_eq!(
            classify_termination(SESSION_SWITCH),
            TerminationTextKey::Disconnected
        );
        assert_eq!(
            classify_termination(UNUSABLE_ANSWER),
            TerminationTextKey::Unexpected(UNUSABLE_ANSWER)
        );
    }

    #[test]
    fn an_unusable_answer_and_this_devices_own_errors_blame_neither_the_pc_nor_a_firewall() {
        for code in [UNUSABLE_ANSWER, PACKED_444_REFUSED, 13, 10013] {
            assert_eq!(
                classify_startup_failure(false, Some("RTSP handshake"), false, code),
                StartupFailureKind::NotStarted(code)
            );
        }
        assert_eq!(
            classify_startup_failure(false, Some("input stream establishment"), false, 98),
            StartupFailureKind::NotStarted(98)
        );
        for code in [-1, 13] {
            assert_eq!(
                classify_startup_failure(false, Some("audio stream establishment"), false, code),
                StartupFailureKind::AudioStart
            );
        }
    }

    #[test]
    fn start_cause_omits_finding_pc() {
        assert_eq!(classify_start_cause("name resolution"), None);
        assert_eq!(classify_start_cause("Platform initialization"), None);
        assert_eq!(
            classify_start_cause("RTSP handshake"),
            Some(StartCauseKey::DidNotFinish)
        );
    }
}
