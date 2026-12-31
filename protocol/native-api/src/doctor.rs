//! `GET /stream/doctor` and `POST /stream/doctor/apply` (Stream Doctor 2.0),
//! while the host lists [`crate::feature::STREAM_DOCTOR_V2`]: which host stage
//! lost the caller's stream time over the last [`WINDOW_SECONDS`], the facts
//! of its encoder, and the session-only remedies the host can apply and undo.
//!
//! The host reads what it already measures (the stutter report's stage
//! attribution and the pipeline frame rates); nothing here is sampled per
//! frame for the doctor. The client fuses it with its own network, decode and
//! display measurements (`nightjar_policy::doctor_v2`).
use serde::{Deserialize, Serialize};

/// [`DoctorSnapshot::schema_version`] of this crate.
pub const SCHEMA_VERSION: u32 = 1;
/// The span the host's stage attribution covers, as the client's own report.
pub const WINDOW_SECONDS: u32 = 30;
/// A bitrate step-down never goes below this, as the client's own trial.
pub const TRIAL_FLOOR_KBPS: u32 = 500;

/// A stage of the host's path, in path order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostStage {
    /// The capture's age when the picture was taken, its wait included.
    Capture,
    /// Colour conversion up to the encoder accepting the picture.
    Convert,
    /// The encoder's work.
    Encode,
    /// The host's queue and packetizing.
    Packetize,
    /// The paced sender and Windows' send calls.
    Send,
    /// A stage from a newer host.
    #[serde(other)]
    Unknown,
}

/// A remedy the host applies and undoes for the caller's stream only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemedyId {
    /// The live encoder bitrate a fifth lower, not below [`TRIAL_FLOOR_KBPS`].
    BitrateStepdown,
    /// Fill idle video-socket gaps with tiny 4-byte keep-awake datagrams so aggressive
    /// Wi-Fi power saving does not batch the stream into choppy bursts.
    WifiKeepAwake,
    /// Read the game's picture as HDR10 (PQ, BT.2020) although Windows reports an ordinary one:
    /// the way out of washed-out colours in games that switch HDR on through the graphics
    /// card's own interface. For this stream; the PC's `hdr_picture` setting keeps it per game.
    Hdr10Picture,
    /// Play the running game on the PC's real HDR display from its next start on. The one remedy
    /// that is saved, as the game's own settings, so it needs the Host control permission; undo
    /// puts the game's previous settings back.
    HdrDisplay,
    /// Give this stream's Xbox controllers that games can't see the pad that works without focus
    /// (`gamepad = xinput_x360`), which needs no Xbox driver of Windows'. The type its player
    /// chose stays saved.
    XinputPad,
    /// A remedy from a newer host; a request naming it is refused.
    #[serde(other)]
    Unknown,
}

/// Something the host knows is wrong with the caller's stream right now, beyond late pictures:
/// no sound, a controller games do not see, a picture that stopped. It is listed while it lasts
/// and names only the kind, never the host's error text; the client says it in its own language.
/// In the order a client shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostProblem {
    /// The capture or the encoder failed and is being restarted; the picture stands still.
    PictureStopped,
    /// The display the stream shows went away; the host waits for it.
    DisplayLost,
    /// The game window the stream shows went away; the host waits for it.
    WindowLost,
    /// The audio worker ended: silence until the device reconnects.
    SoundStopped,
    /// The host cannot capture its sound, sends silence and retries.
    SoundUnavailable,
    /// The host sends one app's sound only and has not found the app, or cannot capture it.
    AppSoundMissing,
    /// The client's audio path never reached the host.
    SoundNotConnected,
    /// Virtual controllers need elevation on the PC.
    ControllerAdmin,
    /// The host identified a missing or broken virtual controller driver.
    ControllerRepair,
    /// Virtual controllers unavailable, including reports from hosts without a specific cause.
    #[serde(rename = "controller_unavailable", alias = "controller_driver")]
    ControllerDriver,
    /// A virtual controller was made, but Windows never showed it to games.
    ControllerUnseen,
    /// Windows has no driver for the Xbox One or Series controller this stream's player chose, as
    /// on Windows Server, or didn't load it, so games can't see the controller.
    /// [`RemedyId::XinputPad`] is on offer.
    XboxControllerUnseen,
    /// The host has no input path for this stream yet, or not for its controllers.
    InputNotReady,
    /// Windows refuses the injected input, mostly at the lock screen or a permission prompt.
    InputBlocked,
    /// The device sends input its permissions on the host do not allow.
    InputNotAllowed,
    /// Windows keeps another display as the main one, so games open there.
    GamesOnMonitor,
    /// Windows' four Xbox controllers are taken, so one of this device's plays as a DualShock 4.
    XboxControllersFull,
    /// Automatic gave a controller the pad that works without focus, as this Windows has no
    /// driver for the Xbox Series one.
    XboxStandIn,
    /// The game's picture looks like HDR10, but Windows reports an ordinary one, so its colours
    /// are washed out. A guess from the picture: [`RemedyId::Hdr10Picture`] is the player's call.
    HdrPictureUnlabelled,
    /// The running game offers HDR only on a display connected to the graphics card, and this
    /// stream shows a virtual one: its HDR switch stays grey. [`RemedyId::HdrDisplay`] is on
    /// offer while the PC has a real HDR display.
    HdrNeedsRealDisplay,
    /// A problem from a newer host.
    #[serde(other)]
    Unknown,
}

/// `GET /stream/doctor`, and the answer of `POST /stream/doctor/apply`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorSnapshot {
    pub schema_version: u32,
    /// The caller has a stream on this host (as owner or guest).
    pub session_active: bool,
    /// The caller owns the game's stream: only the owner applies host remedies.
    pub caller_is_owner: bool,
    pub window_seconds: u32,
    /// Null without a stream.
    pub encoder: Option<EncoderFacts>,
    /// Null without a stream or before the first window of pictures.
    pub host_stages: Option<HostStages>,
    #[serde(default)]
    pub active_trials: Vec<ActiveTrial>,
    #[serde(default)]
    pub eligible_remedies: Vec<EligibleRemedy>,
    /// What the host knows is wrong now, the most disruptive first; empty from a host that
    /// predates the field.
    #[serde(default)]
    pub problems: Vec<HostProblem>,
}

/// The stream's encoder as it runs now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncoderFacts {
    /// The host's encoder name (`amf`, `nvenc`, `pyrowave`, or one from a newer host).
    pub backend: String,
    /// `h264`, `hevc`, `av1` or `pyrowave`.
    pub codec: String,
    pub hdr: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The encoder's live bitrate, 0 when unknown.
    pub live_bitrate_kbps: u32,
    /// The video FEC share of the next frame.
    pub fec_percent: u32,
}

/// Which host stage lost time over the window, from the stutter report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStages {
    /// New pictures measured in the window.
    pub pictures: u64,
    /// Pictures at least half a frame later than the stream's usual path.
    pub late_pictures: u64,
    /// The stage with the most lost time, null when too little was lost.
    pub dominant_stage: Option<HostStage>,
    /// Time the late pictures lost, per stage, in microseconds.
    pub lost_us: StageTimes,
    /// The pipeline frame rates over the last second, null before the first.
    pub pipeline_rates: Option<PipelineRates>,
}

/// One value per [`HostStage`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageTimes {
    pub capture: u64,
    pub convert: u64,
    pub encode: u64,
    pub packetize: u64,
    pub send: u64,
}

/// Frames per second in mHz, null for a stage the host did not count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineRates {
    /// Frames the game or desktop presented.
    pub source_mhz: Option<u32>,
    pub capture_mhz: Option<u32>,
    /// Frames submitted to the encoder.
    pub submit_mhz: Option<u32>,
    /// Encoded frames sent.
    pub output_mhz: Option<u32>,
    /// Frames resent without new content.
    pub repeat_mhz: Option<u32>,
}

/// A remedy in force for this stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTrial {
    pub trial_id: String,
    pub remedy: RemedyId,
    /// For [`RemedyId::BitrateStepdown`], kbps.
    pub applied_value: u32,
    pub previous_value: u32,
    /// False once something else changed the same setting: undo would clobber it.
    pub can_undo: bool,
}

/// A remedy the host can apply now, or why it cannot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EligibleRemedy {
    pub id: RemedyId,
    pub configurable: bool,
    /// The bitrate a [`RemedyId::BitrateStepdown`] asks for.
    #[serde(default)]
    pub target_kbps: Option<u32>,
    /// The display a [`RemedyId::HdrDisplay`] plays the game on, by its name for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// Why not, by a stable name (`not_owner`, `permission_required`,
    /// `at_minimum`, `trial_active`, `bitrate_unknown`, or one from a newer
    /// host); null when configurable.
    #[serde(default)]
    pub reason: Option<String>,
    /// The same in plain English, null when configurable.
    #[serde(default)]
    pub message: Option<String>,
}

/// Apply or undo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorAction {
    Apply,
    Undo,
}

/// The body of `POST /stream/doctor/apply`; an unknown field is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorApplyRequest {
    pub action: DoctorAction,
    pub remedy: RemedyId,
    /// The trial to undo; null for apply.
    #[serde(default)]
    pub trial_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_hosts_stage_and_remedy_still_parse() {
        let snapshot: DoctorSnapshot = serde_json::from_str(
            r#"{"schema_version":2,"session_active":true,"caller_is_owner":false,
            "window_seconds":30,"encoder":null,"host_stages":{"pictures":5,"late_pictures":1,
            "dominant_stage":"scanout","lost_us":{"capture":0,"convert":0,"encode":0,
            "packetize":0,"send":0},"pipeline_rates":null},
            "eligible_remedies":[{"id":"fec_auto","configurable":true}],
            "problems":["sound_stopped","fan_noise"],"extra":1}"#,
        )
        .unwrap();
        assert_eq!(snapshot.eligible_remedies[0].display, None);
        let stages = snapshot.host_stages.unwrap();
        assert_eq!(stages.dominant_stage, Some(HostStage::Unknown));
        assert_eq!(snapshot.eligible_remedies[0].id, RemedyId::Unknown);
        assert!(snapshot.active_trials.is_empty());
        assert_eq!(
            snapshot.problems,
            [HostProblem::SoundStopped, HostProblem::Unknown]
        );
    }

    #[test]
    fn a_host_without_problems_in_its_answer_reports_none() {
        let snapshot: DoctorSnapshot = serde_json::from_str(
            r#"{"schema_version":1,"session_active":true,"caller_is_owner":true,
            "window_seconds":30,"encoder":null,"host_stages":null}"#,
        )
        .unwrap();
        assert!(snapshot.problems.is_empty());
    }

    #[test]
    fn the_hdr_names_are_the_documented_ones() {
        let snapshot: DoctorSnapshot = serde_json::from_str(
            r#"{"schema_version":1,"session_active":true,"caller_is_owner":true,
            "window_seconds":30,"encoder":null,"host_stages":null,
            "eligible_remedies":[{"id":"hdr10_picture","configurable":true},
            {"id":"hdr_display","configurable":true,"display":"Living room TV"}],
            "problems":["hdr_picture_unlabelled","hdr_needs_real_display"]}"#,
        )
        .unwrap();
        assert_eq!(
            snapshot.problems,
            [
                HostProblem::HdrPictureUnlabelled,
                HostProblem::HdrNeedsRealDisplay
            ]
        );
        assert_eq!(snapshot.eligible_remedies[0].id, RemedyId::Hdr10Picture);
        assert_eq!(snapshot.eligible_remedies[1].id, RemedyId::HdrDisplay);
        assert_eq!(
            snapshot.eligible_remedies[1].display.as_deref(),
            Some("Living room TV")
        );
        // Without a display the field stays off the wire, as older hosts send it.
        let plain = serde_json::to_string(&snapshot.eligible_remedies[0]).unwrap();
        assert!(!plain.contains("display"), "{plain}");
    }

    #[test]
    fn a_request_refuses_unknown_fields() {
        let undo: DoctorApplyRequest = serde_json::from_str(
            r#"{"action":"undo","remedy":"bitrate_stepdown","trial_id":"t-1"}"#,
        )
        .unwrap();
        assert_eq!(undo.action, DoctorAction::Undo);
        assert!(
            serde_json::from_str::<DoctorApplyRequest>(
                r#"{"action":"apply","remedy":"bitrate_stepdown","percent":50}"#
            )
            .is_err()
        );
        let apply: DoctorApplyRequest =
            serde_json::from_str(r#"{"action":"apply","remedy":"bitrate_stepdown"}"#).unwrap();
        assert_eq!(apply.trial_id, None);
    }
}
