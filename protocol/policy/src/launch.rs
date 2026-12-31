//! Launching and leaving a stream: what a tap on a PC does, whether leaving quits the game, which
//! endings stop on a dialog, and how a PC offers Input-only.
//!
//! Android's `LaunchPolicy.java`, `StreamExitPolicy.java` and `InputOnlyPolicy.java`. [`Role`] and
//! [`Control`] mirror Android's `NvApp` enums (the desktop client's `AppRole` and `AppControl`), so
//! those stay out of here.

use rubylight_protocol::control::DEVICE_LOST;
use serde_json::Value;

use crate::trace::{Args, Subject};

/// What a launch starts on the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Stream,
    RemoteMonitor,
    InputOnly,
}

/// Host control tiles; [`Control::None`] is an ordinary app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    None,
    Resume,
    DisconnectMonitor,
    DisconnectInput,
    Terminate,
    Monitor,
    Input,
    RunningGame,
}

/// With quick resume on, a tap on a PC that runs a game goes straight back into that game;
/// otherwise, and for any other PC, the tap opens its library.
pub fn resumes_on_pc_tap(quick_resume: bool, game_running: bool) -> bool {
    quick_resume && game_running
}

/// Quit on leave is offered for a game stream this device may quit; actions and other roles end
/// differently. The PC's desktop has no game to quit: there it stays only where it was `chosen`
/// before, so that it can be turned off.
pub fn offers_quit_on_leave(
    can_launch: bool,
    control: Control,
    role: Role,
    desktop: bool,
    chosen: bool,
) -> bool {
    can_launch && control == Control::None && role == Role::Stream && (!desktop || chosen)
}

/// What the player leaves with Leave, which decides its words and its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Leaving {
    /// The game keeps running on the PC.
    #[default]
    Game,
    /// The game is set to quit too: Leave is Quit game, and asks first.
    QuitsGame,
    /// The PC's desktop. No game runs, so Leave is the one way out and nothing is lost by it.
    Desktop,
}

impl Leaving {
    /// `quits`: this leave also quits what the PC runs ([`quits_on_leave`]).
    pub fn of(desktop: bool, quits: bool) -> Self {
        match (desktop, quits) {
            (true, _) => Self::Desktop,
            (false, true) => Self::QuitsGame,
            (false, false) => Self::Game,
        }
    }
}

// moonlight-common-c's ML_ERROR_* termination codes and Nightjar's CLIENT_ERROR_DECODER.
const GRACEFUL_TERMINATION: i32 = 0;
const NO_VIDEO_TRAFFIC: i32 = -100;
const NO_VIDEO_FRAME: i32 = -101;
const UNEXPECTED_EARLY_TERMINATION: i32 = -102;
const PROTECTED_CONTENT: i32 = -103;
const FRAME_CONVERSION: i32 = -104;
pub const CLIENT_ERROR_DECODER: i32 = -107;

/// Whether leaving a stream also quits its game. Only a leave the player asks for can quit; a lost
/// connection, an error or the host ending the stream never does, so the game is still there to
/// resume. Nor does leaving Dual screen mode's second screen: the game is still on the first.
pub fn quits_on_leave(
    quit_on_leave_chosen: bool,
    role: Role,
    connected: bool,
    second_screen: bool,
) -> bool {
    quit_on_leave_chosen && connected && role == Role::Stream && !second_screen
}

/// Whether a stream that ended with `error_code` stops on a dialog the player has to read. That is
/// an error that comes with advice: the port test says the network blocks the stream, no video
/// ever arrived, no complete frame, the PC failed to start, encode or keep up the stream
/// ([`host_ended_stream`]), or this device's video decoder failed. The host ending the stream as
/// asked or going away, a lost connection and a timeout close the stream with a message instead.
/// A network grace period that may have run out and used up automatic reconnecting also keep the
/// dialog, for its advice and its Reconnect button.
pub fn termination_needs_action(
    error_code: i32,
    port_test_blocked: bool,
    network_grace_gave_up: bool,
    recovery_exhausted: bool,
) -> bool {
    if error_code == GRACEFUL_TERMINATION {
        return false;
    }
    port_test_blocked
        || network_grace_gave_up
        || recovery_exhausted
        || host_ended_stream(error_code)
        || matches!(
            error_code,
            NO_VIDEO_TRAFFIC | NO_VIDEO_FRAME | CLIENT_ERROR_DECODER
        )
}

/// Whether the PC itself ended the stream with `error_code`, so it may say why
/// (`RustHostLastFailure`): moonlight-common-c's codes for the PC's termination reasons, and the
/// HRESULTs it passes through unchanged (`0x80004005`, the generic failure). Lost connections,
/// timeouts, socket errors and this device's own failures are not.
pub fn host_ended_stream(error_code: i32) -> bool {
    matches!(
        error_code,
        UNEXPECTED_EARLY_TERMINATION | PROTECTED_CONTENT | FRAME_CONVERSION
    ) || error_code < -0xFFFF
}

/// Whether the PC may say why the stream that ended with `error_code` failed: it ended the stream
/// itself ([`host_ended_stream`]), or no picture ever came and it keeps why (`keeps_why`,
/// [`crate::http::HostCapabilities::keeps_failure_reason`]).
pub fn host_may_say_why(error_code: i32, keeps_why: bool) -> bool {
    host_ended_stream(error_code)
        || (keeps_why && matches!(error_code, NO_VIDEO_TRAFFIC | NO_VIDEO_FRAME))
}

/// How long a stream waits for the first video from the PC, in milliseconds. A PC that keeps why a
/// stream failed (`keeps_why`) ends one without a picture by itself: ten seconds after it heard
/// nothing from this device, twelve after it asked for its own screen, and its display may take a
/// few seconds before that. This device waits a little longer, so that the player reads the
/// reason, and a slow PC still gets its picture across. An automatic reconnect (`reconnects`) has
/// its own time limit, and any other PC has moonlight-common-c's ten seconds.
pub const fn first_video_wait_ms(keeps_why: bool, reconnects: bool) -> u32 {
    if keeps_why && !reconnects {
        20_000
    } else {
        10_000
    }
}

const HOST_FAILED: i32 = 0x8000_4005_u32 as i32;
const DISCONNECTED: i32 = -1;

/// The code of a stream whose PC, just back from a long silence, said that it failed: a lost
/// connection, which reconnects, unless `reason` (`RustHostLastFailure`) names something else that
/// ended it meanwhile, such as the player removing a guest. A PC that gives no reason, or no answer
/// in time, only lost this device.
pub fn code_after_silence(reason: Option<&str>) -> i32 {
    match reason.map(str::trim) {
        None | Some("" | DEVICE_LOST) => DISCONNECTED,
        Some(_) => HOST_FAILED,
    }
}

/// Whether a start failed in the RTSP handshake, where a PC that refuses the stream keeps why for
/// the device (`RustHostLastFailure`). Both engines name the stage `"RTSP handshake"`.
pub fn refused_in_handshake(stage: Option<&str>) -> bool {
    stage == Some("RTSP handshake")
}

/// How this device offers Input-only on one PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputOnlyMode {
    /// The host's own Input-only tile; no video starts.
    Native,
    /// A small ordinary stream whose video and audio are discarded unseen.
    SmallStream,
    /// Not offered: the setting is off.
    Off,
}

/// Why a PC cannot take a small-stream Input-only session now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputOnlyBlocker {
    Pair,
    ViewPermission,
    InputPermission,
}

// The smallest stream every host accepts: 16:9, a frame rate GameStream offers, and the lowest
// bitrate the settings allow.
pub const SMALL_WIDTH: u32 = 640;
pub const SMALL_HEIGHT: u32 = 360;
pub const SMALL_FPS: u32 = 30;
pub const SMALL_BITRATE_KBPS: u32 = 500;
// Hosts add 20% forward error correction to video by default, and send stereo audio at the normal
// quality the core asks for at this bitrate.
const VIDEO_FEC_PERCENT: u32 = 20;
const AUDIO_KBPS: u32 = 96;

// Apollo permission bits, as serverinfo reports them.
pub const PERMISSION_INPUT: u64 = 0x0000_1F00;
pub const PERMISSION_VIEW: u64 = 1 << 25;
pub const PERMISSION_LAUNCH: u64 = 1 << 26;

/// `remote_session_tiles` is the host's `RemoteSessionTiles` feature; `host_lists_input_only`
/// says its app list has an Input-only tile.
pub fn input_only_mode(
    any_host_enabled: bool,
    remote_session_tiles: bool,
    host_lists_input_only: bool,
) -> InputOnlyMode {
    if host_lists_input_only || remote_session_tiles {
        InputOnlyMode::Native
    } else if any_host_enabled {
        InputOnlyMode::SmallStream
    } else {
        InputOnlyMode::Off
    }
}

/// Why this PC cannot take a small-stream Input-only session now, or `None` when it can.
/// `permission` is `None` for hosts that report no permissions; they allow everything.
pub fn small_stream_blocker(paired: bool, permission: Option<u64>) -> Option<InputOnlyBlocker> {
    let has = |mask: u64| match permission {
        None => true,
        Some(bits) => bits & mask != 0,
    };
    if !paired {
        Some(InputOnlyBlocker::Pair)
    } else if !has(PERMISSION_VIEW | PERMISSION_LAUNCH) {
        Some(InputOnlyBlocker::ViewPermission)
    } else if !has(PERMISSION_INPUT) {
        Some(InputOnlyBlocker::InputPermission)
    } else {
        None
    }
}

/// Whether a small-stream session for this game leaves the host's running game alone.
pub fn keeps_running_game(host_running_game: bool, this_game_running: bool) -> bool {
    !host_running_game || this_game_running
}

/// What the small stream costs on the network at most, in kbit/s.
pub const fn estimated_kbps() -> u32 {
    SMALL_BITRATE_KBPS * (100 + VIDEO_FEC_PERCENT) / 100 + AUDIO_KBPS
}

/// [`estimated_kbps`] over an hour, in megabytes.
pub const fn estimated_megabytes_per_hour() -> u32 {
    estimated_kbps() * 3600 / 8 / 1000
}

fn role(value: Option<&str>) -> Result<Role, String> {
    match value {
        Some("stream") => Ok(Role::Stream),
        Some("remote_monitor") => Ok(Role::RemoteMonitor),
        Some("input_only") => Ok(Role::InputOnly),
        _ => Err(format!("unknown role {value:?}")),
    }
}

fn control(value: Option<&str>) -> Result<Control, String> {
    match value {
        Some("none") => Ok(Control::None),
        Some("resume") => Ok(Control::Resume),
        Some("disconnect_monitor") => Ok(Control::DisconnectMonitor),
        Some("disconnect_input") => Ok(Control::DisconnectInput),
        Some("terminate") => Ok(Control::Terminate),
        Some("monitor") => Ok(Control::Monitor),
        Some("input") => Ok(Control::Input),
        Some("running_game") => Ok(Control::RunningGame),
        _ => Err(format!("unknown control {value:?}")),
    }
}

fn flag(args: &Value, i: usize) -> Result<bool, String> {
    args[i]
        .as_bool()
        .ok_or_else(|| format!("argument {i} is not a boolean: {}", args[i]))
}

/// The traced Java class. All three are static only, so their traces have `"new": null`.
#[derive(Clone, Copy)]
pub(crate) enum Traced {
    Launch,
    Exit,
    InputOnly,
}

pub(crate) fn traced(policy: Traced, args: &Value) -> Result<Box<dyn Subject>, String> {
    if !args.is_null() {
        return Err("static policy: new must be null".into());
    }
    Ok(Box::new(policy))
}

impl Subject for Traced {
    fn call(&mut self, method: &str, args: &Value) -> Result<Value, String> {
        match (*self, method) {
            (Traced::Launch, "resumes_on_pc_tap") => {
                Args::new(args, 2)?;
                Ok(resumes_on_pc_tap(flag(args, 0)?, flag(args, 1)?).into())
            }
            (Traced::Launch, "offers_quit_on_leave") => {
                let a = Args::new(args, 5)?;
                Ok(offers_quit_on_leave(
                    flag(args, 0)?,
                    control(a.text(1)?)?,
                    role(a.text(2)?)?,
                    flag(args, 3)?,
                    flag(args, 4)?,
                )
                .into())
            }
            (Traced::Exit, "quits_on_leave") => {
                let a = Args::new(args, 4)?;
                Ok(quits_on_leave(
                    flag(args, 0)?,
                    role(a.text(1)?)?,
                    flag(args, 2)?,
                    flag(args, 3)?,
                )
                .into())
            }
            (Traced::Exit, "termination_needs_action") => {
                let a = Args::new(args, 4)?;
                let (blocked, grace, exhausted) = (flag(args, 1)?, flag(args, 2)?, flag(args, 3)?);
                Ok(termination_needs_action(a.int(0)?, blocked, grace, exhausted).into())
            }
            (Traced::Exit, "host_ended_stream") => {
                let a = Args::new(args, 1)?;
                Ok(host_ended_stream(a.int(0)?).into())
            }
            (Traced::Exit, "refused_in_handshake") => {
                let a = Args::new(args, 1)?;
                Ok(refused_in_handshake(a.text(0)?).into())
            }
            (Traced::InputOnly, "mode") => {
                Args::new(args, 3)?;
                let mode = input_only_mode(flag(args, 0)?, flag(args, 1)?, flag(args, 2)?);
                Ok(match mode {
                    InputOnlyMode::Native => "native",
                    InputOnlyMode::SmallStream => "small_stream",
                    InputOnlyMode::Off => "off",
                }
                .into())
            }
            (Traced::InputOnly, "small_stream_blocker") => {
                let a = Args::new(args, 2)?;
                // Java's absent permissions are -1.
                let permission = match a.int::<i64>(1)? {
                    -1 => None,
                    _ => Some(a.int(1)?),
                };
                Ok(match small_stream_blocker(flag(args, 0)?, permission) {
                    Some(InputOnlyBlocker::Pair) => "pair".into(),
                    Some(InputOnlyBlocker::ViewPermission) => "view_permission".into(),
                    Some(InputOnlyBlocker::InputPermission) => "input_permission".into(),
                    None => Value::Null,
                })
            }
            (Traced::InputOnly, "keeps_running_game") => {
                Args::new(args, 2)?;
                Ok(keeps_running_game(flag(args, 0)?, flag(args, 1)?).into())
            }
            (Traced::InputOnly, "estimated_kbps") => {
                Args::new(args, 0).map(|_| estimated_kbps().into())
            }
            (Traced::InputOnly, "estimated_megabytes_per_hour") => {
                Args::new(args, 0).map(|_| estimated_megabytes_per_hour().into())
            }
            _ => Err(format!("unknown method {method}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_screen_never_quits_on_leave() {
        assert!(quits_on_leave(true, Role::Stream, true, false));
        assert!(!quits_on_leave(true, Role::Stream, true, true));
    }

    #[test]
    fn decoder_failure_keeps_the_dialog() {
        assert!(termination_needs_action(
            CLIENT_ERROR_DECODER,
            false,
            false,
            false
        ));
    }

    #[test]
    fn after_a_silence_only_a_reason_of_the_pcs_own_ends_the_stream() {
        use crate::http::guest_ended;
        use crate::recovery::recovers_termination;
        for lost in [
            None,
            Some(""),
            Some(" "),
            Some("the client's control stream timed out"),
        ] {
            let code = code_after_silence(lost);
            assert!(recovers_termination(code, true), "{lost:?}");
        }
        // A guest who was removed or whose time is up.
        let removed = "The player removed you from the game";
        let expired = "Your time as a guest in this game ended";
        assert!(guest_ended(removed) && guest_ended(expired));
        // And failures of the PC's own.
        let (capture, window) = (
            "the capture failed: device removed",
            "the streamed window closed",
        );
        for ended in [removed, expired, capture, window] {
            let code = code_after_silence(Some(ended));
            assert!(!recovers_termination(code, true), "{ended}");
            assert!(host_ended_stream(code), "{ended}: its text is shown");
        }
    }

    #[test]
    fn host_ended_stream_and_handshake_refusal_match_exit_policy() {
        assert!(host_ended_stream(UNEXPECTED_EARLY_TERMINATION));
        assert!(host_ended_stream(PROTECTED_CONTENT));
        assert!(host_ended_stream(FRAME_CONVERSION));
        assert!(host_ended_stream(0x8000_4005_u32 as i32));
        assert!(!host_ended_stream(0));
        assert!(!host_ended_stream(CLIENT_ERROR_DECODER));
        assert!(!host_ended_stream(-1));
        assert!(refused_in_handshake(Some("RTSP handshake")));
        assert!(!refused_in_handshake(Some("control stream establishment")));
        assert!(!refused_in_handshake(None));
    }

    #[test]
    fn a_pc_that_keeps_why_gives_up_before_this_device_does() {
        // Its own limits (`ping_timeout`, `CAPTURE_START_WAIT`), after some seconds for its display.
        let (hears_nothing, no_capture, display) = (10_000, 12_000, 5_000);
        let wait = first_video_wait_ms(true, false);
        assert!(wait > hears_nothing + display && wait > no_capture + display);
        // Any other PC, and a reconnect, whose time is limited: as long as ever.
        for (keeps_why, reconnects) in [(false, false), (false, true), (true, true)] {
            assert_eq!(first_video_wait_ms(keeps_why, reconnects), 10_000);
        }
    }

    #[test]
    fn a_stream_without_a_picture_asks_a_pc_that_keeps_why() {
        for code in [NO_VIDEO_TRAFFIC, NO_VIDEO_FRAME] {
            assert!(host_may_say_why(code, true), "{code}");
            assert!(!host_may_say_why(code, false), "{code}");
        }
        // A stream the PC ended asks as before; one this device ended or lost doesn't.
        assert!(host_may_say_why(0x8000_4005_u32 as i32, false));
        assert!(host_may_say_why(UNEXPECTED_EARLY_TERMINATION, true));
        for code in [0, -1, CLIENT_ERROR_DECODER, 110] {
            assert!(!host_may_say_why(code, true), "{code}");
        }
    }
}
