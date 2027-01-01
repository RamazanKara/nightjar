//! Paired Work controller session control, `/api/native/v1/workstation/*`.
//!
//! The seven routes let an attached Work controller (or, for `status` and
//! `watch`, a viewer) read the workstation's state and drive its lifetime:
//! start, resume and hand off control, manage viewers, displays, apps and
//! peripherals, and issue the expiring browser attach grants. Every POST
//! carries the caller's opaque attachment token, the generation it belongs
//! to and an increasing nonzero request id, never in a URL.
//!
//! The host serves these routes only while a real, verified Work provider is
//! registered and the caller holds a live Work grant (view or control) on the
//! matching access path; gaming grants and second screens never qualify. The
//! feature string is [`crate::feature::WORKSTATION_CONTROL`].
//!
//! Requests are strict (`deny_unknown_fields`, at most [`MAX_REQUEST_BYTES`]);
//! responses ignore unknown fields and unknown enum values decode as
//! `Unknown`, so v1 stays additive.

use serde::{Deserialize, Serialize};

pub const STATUS_PATH: &str = "/workstation/status";
pub const SESSION_PATH: &str = "/workstation/session";
pub const VIEWERS_PATH: &str = "/workstation/viewers";
pub const DISPLAYS_PATH: &str = "/workstation/displays";
pub const APPS_PATH: &str = "/workstation/apps";
pub const MANAGE_PATH: &str = "/workstation/manage";
pub const BROWSER_PATH: &str = "/workstation/browser";
pub const FILES_PATH: &str = "/workstation/files";

/// The ALPN every attachment ticket names. It never changes per host or call.
pub const WORK_ALPN: &str = "rubylight-work/1";

/// Request bodies are at most 16 KiB, matching the native API's limit.
pub const MAX_REQUEST_BYTES: usize = 16 * 1024;
/// Attachment tokens are opaque and short; longer values are refused.
pub const MAX_ATTACHMENT_BYTES: usize = 512;
/// Maximum UTF-8 byte length of an opaque directory paging cursor.
pub const MAX_FILE_CURSOR_BYTES: usize = 256;
/// Maximum UTF-8 byte length of a single file or directory entry name.
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// Hard 16 GiB file transfer limit matching `RWFT`.
pub const MAX_FILE_SIZE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Maximum number of explicit viewer visit IDs in a single presentation switch.
pub const MAX_REAUTHORIZE_VIEWERS: usize = 64;
/// A browser attach grant lives at least one minute.
pub const MIN_BROWSER_SECONDS: u32 = 60;
/// A browser attach grant lives at most one week.
pub const MAX_BROWSER_SECONDS: u32 = 604_800;

/// The fields every workstation POST carries. The attachment is the caller's
/// opaque token from its ticket, empty only for the actions that create one
/// (`start`, `resume`, `watch`).
pub fn validate_envelope(
    attachment: &str,
    generation: u64,
    request_id: u64,
) -> Result<(), &'static str> {
    if attachment.len() > MAX_ATTACHMENT_BYTES || attachment.chars().any(char::is_control) {
        return Err("the attachment token is too long or carries control characters");
    }
    if generation == 0 {
        return Err("generation must be nonzero");
    }
    if request_id == 0 {
        return Err("request_id must be nonzero");
    }
    Ok(())
}

/// Envelope validation for routes that strictly require an active attachment token.
fn validate_required_attachment(
    attachment: &str,
    generation: u64,
    request_id: u64,
) -> Result<(), &'static str> {
    validate_envelope(attachment, generation, request_id)?;
    if attachment.is_empty() {
        return Err("this route must name the live attachment token");
    }
    Ok(())
}

/// How one member participates in the workstation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkRole {
    Control,
    Viewer,
    #[serde(other)]
    Unknown,
}

/// The workstation lifetime phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkPhase {
    /// A verified workstation is running and can admit attachments.
    Active,
    /// Work keeps running with no device attached; a controller can resume.
    Detached,
    /// Isolation evidence was lost; only recovery can bring work back.
    Blocked,
    /// No workstation is running (the default).
    Ended,
    #[serde(other)]
    Unknown,
}

/// Why an authorized caller's action was refused. Travels in the session
/// reply's structured refusal; the host maps the others to HTTP errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// No workstation is running (or it is blocked).
    NotActive,
    /// The caller already holds an attachment of the requested role.
    AlreadyAttached,
    /// The attachment token, generation or path no longer matches.
    StaleAttachment,
    /// The caller's live Work grant does not allow this action.
    NotPermitted,
    /// The grant does not cover the internet (WAN) path.
    WanNotGranted,
    /// The caller's `expected_generation` or `expected_revision` is stale.
    RevisionConflict,
    /// `end` or `restart` without its explicit confirmation flag.
    ConfirmRequired,
    /// The PC owner must approve this attachment first.
    ApprovalRequired,
    /// The request misuses the protocol (a reused request id, a bad value).
    InvalidRequest,
    #[serde(other)]
    Unknown,
}

/// Effective orientation of a workstation display, matching `(width, height)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrientation {
    #[default]
    Landscape,
    Portrait,
    LandscapeFlipped,
    PortraitFlipped,
    #[serde(other)]
    Unknown,
}

impl From<crate::workspace::Orientation> for WorkOrientation {
    fn from(orientation: crate::workspace::Orientation) -> Self {
        match orientation {
            crate::workspace::Orientation::Landscape => Self::Landscape,
            crate::workspace::Orientation::Portrait => Self::Portrait,
            crate::workspace::Orientation::LandscapeFlipped => Self::LandscapeFlipped,
            crate::workspace::Orientation::PortraitFlipped => Self::PortraitFlipped,
        }
    }
}

/// The lifecycle state of one workstation application. No titles, paths or
/// process identifiers travel here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppState {
    Closed,
    Preparing,
    Running,
    /// The host cannot currently confirm the app's state; nothing is assumed.
    Uncertain,
    #[serde(other)]
    Unknown,
}

/// What kind of workstation process a summary describes. No names or paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessKind {
    /// A workstation application.
    App,
    /// The pinned workstation worker.
    Worker,
    #[serde(other)]
    Unknown,
}

/// A peripheral class that must be granted explicitly, one class at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeripheralClass {
    Playback,
    Microphone,
    Webcam,
    Printer,
    Usb,
    Tablet,
    SecurityKey,
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Status (GET)
// ---------------------------------------------------------------------------

/// One attached member, projected without any workstation detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberSummary {
    /// This browser may return but has no active desktop connection.
    #[serde(default, skip_serializing_if = "is_false")]
    pub away: bool,
    pub role: WorkRole,
    /// The paired device's name, as the host knows it.
    pub device: String,
    pub since_unix_ms: u64,
}

/// The caller's own effective Work grants, as the host sees them live.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallerStatus {
    pub role: WorkRole,
    pub wan: bool,
    pub control: bool,
    pub terminal: bool,
    pub clipboard_read: bool,
    pub clipboard_write: bool,
    pub files_read: bool,
    pub files_write: bool,
    pub notifications: bool,
    /// The PC owner must approve the next attachment before it can act.
    pub approval_required: bool,
    pub peripherals: Vec<PeripheralClass>,
}

impl CallerStatus {
    /// True only when this caller holds control and an explicit security-key grant.
    pub fn has_security_key(&self) -> bool {
        self.control && self.peripherals.contains(&PeripheralClass::SecurityKey)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Optional additive workstation capabilities reported in `GET /workstation/status`.
/// Every flag defaults to `false` for older hosts and remains `false` until live
/// host verification passes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkstationCapabilities {
    /// Host child-session `[MS-RDPEWA]` (`"WebAuthN_Channel"`) bridge passed live
    /// connected-key isolation verification. Always `false` until verified.
    #[serde(default, skip_serializing_if = "is_false")]
    pub security_key: bool,
    /// Host input pipeline accepts `RWIP` v1 kind `7` (`Wheel`) records.
    #[serde(default, skip_serializing_if = "is_false")]
    pub wheel_input: bool,
    /// Host input pipeline accepts `RWIP` v1 kind `8` (`Pen`) records.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pen_input: bool,
    /// Host clipboard channel supports `RWCB` RGBA image items in addition to text.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clipboard_image: bool,
    /// Host file transfer service supports outbound downloads (`Direction::Download`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub files_download: bool,
    /// Cancel an active or paused transfer by its authenticated RWFT stream id.
    #[serde(default, skip_serializing_if = "is_false")]
    pub file_cancel: bool,
    /// Host supports running and streaming multiple approved app windows concurrently.
    #[serde(default, skip_serializing_if = "is_false")]
    pub multi_app: bool,
    /// Host isolated audio worker supports client-to-host microphone forwarding (`RWAU` kind 2).
    #[serde(default, skip_serializing_if = "is_false")]
    pub microphone: bool,
    /// Host supports full-desktop presentation mode in addition to individual app windows.
    #[serde(default, skip_serializing_if = "is_false")]
    pub desktop_presentation: bool,
    /// Host says when it stops sending one window (`RWVD` with an `RWVE` payload), if the
    /// video request asked for it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub window_end: bool,
    /// The PC's owner wants Work in the size of the controlling device's screen: the device
    /// sends `match_client` when it takes control.
    #[serde(default, skip_serializing_if = "is_false")]
    pub match_screen: bool,
    /// An unused browser code lapses after an hour, however long the visit may last. Without it
    /// the code stays good until the visit's end, so a device asks for an hour at most.
    #[serde(default, skip_serializing_if = "is_false")]
    pub browser_code_expiry: bool,
    /// This controller pressed outside the apps it may control on this visit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub desktop_press_refused: bool,
    /// The current controller's stream limits after negotiation and throttling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_limits: Option<VideoLimits>,
}

impl WorkstationCapabilities {
    pub const fn is_empty(&self) -> bool {
        !self.security_key
            && !self.wheel_input
            && !self.pen_input
            && !self.clipboard_image
            && !self.files_download
            && !self.file_cancel
            && !self.multi_app
            && !self.microphone
            && !self.desktop_presentation
            && !self.window_end
            && !self.match_screen
            && !self.browser_code_expiry
            && !self.desktop_press_refused
            && self.video_limits.is_none()
    }
}

/// The targets on the last active feed. These are ceilings, not measured rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoLimits {
    pub profile: VideoProfile,
    pub target_fps: u32,
    pub target_bitrate_kbps: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoProfile {
    Balanced,
    ProtectLocalGaming,
    WorkstationPriority,
    Custom,
}

/// Scoped workstation telemetry: rates only, never identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Telemetry {
    pub video_rate_millihz: u32,
    pub bitrate_kbps: u32,
    /// How old the last verified isolation sample was, in milliseconds.
    pub sample_age_ms: u64,
}

/// `GET /workstation/status`: readiness, phase, members, the caller's grants,
/// counts and scoped telemetry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub revision: u64,
    pub generation: u64,
    pub phase: WorkPhase,
    /// The verified workstation provider can admit (`start`, `resume`, `watch`, or `handoff`).
    pub ready: bool,
    pub controller: Option<MemberSummary>,
    pub viewers: Vec<MemberSummary>,
    pub caller: CallerStatus,
    pub displays: u32,
    pub apps: u32,
    pub peripherals_attached: u32,
    /// Present only while a workstation runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<Telemetry>,
    /// Optional additive host workstation capabilities. Omitted when empty so
    /// older fixtures and hosts stay byte-for-byte compatible.
    #[serde(default, skip_serializing_if = "WorkstationCapabilities::is_empty")]
    pub capabilities: WorkstationCapabilities,
    /// Why the host disconnected the caller's last visit to this workstation. Omitted while
    /// the caller is attached, and by hosts that don't say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnected: Option<Disconnected>,
    /// The workstation is being signed out: `phase` is `ended` and nothing starts
    /// until this is gone. Older hosts answer an End only once it is done.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ending: bool,
}

/// Something at the PC that ended a visit. The workstation goes on, and the device may come
/// back when its user asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disconnected {
    /// Somebody locked the PC, and the console's setting disconnects devices then.
    PcLocked,
    /// A newer host's reason.
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Session (POST)
// ---------------------------------------------------------------------------

/// `POST /workstation/session`: one typed, idempotent lifetime action.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRequest {
    /// The caller's opaque attachment token from its ticket. Empty only for
    /// `start`, `resume` and `watch`, which create the attachment.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    /// The workstation generation the caller last read from `status`; `0` for
    /// none. A mismatch is refused, never silently applied.
    pub expected_generation: u64,
    /// The status revision the caller last read; `0` for none.
    pub expected_revision: u64,
    pub action: SessionAction,
}

impl std::fmt::Debug for SessionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("expected_generation", &self.expected_generation)
            .field("expected_revision", &self.expected_revision)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

impl SessionRequest {
    /// Bounds and shape rules checked before any decision. `start`, `resume`
    /// and `watch` create an attachment and send none; an unaffiliated
    /// `handoff` (Continue here) also names none, while a caller releasing its
    /// own live attachment names it. The remaining actions must name the live
    /// attachment they act on.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_envelope(&self.attachment, self.generation, self.request_id)?;
        let needs_attachment = matches!(
            self.action,
            SessionAction::Disconnect {}
                | SessionAction::Restart { .. }
                | SessionAction::End { .. }
                | SessionAction::SwitchPresentation { .. }
        );
        if needs_attachment && self.attachment.is_empty() {
            return Err("this action must name the live attachment token");
        }
        if let SessionAction::SwitchPresentation {
            target,
            disconnect_viewers,
            reauthorize_viewers,
        } = &self.action
        {
            if *target == PresentationTarget::Apps
                && (*disconnect_viewers || !reauthorize_viewers.is_empty())
            {
                return Err("switching back to apps does not take viewer sharing decisions");
            }
            if *disconnect_viewers && !reauthorize_viewers.is_empty() {
                return Err("cannot disconnect and reauthorize viewers at the same time");
            }
            if reauthorize_viewers.len() > MAX_REAUTHORIZE_VIEWERS {
                return Err("too many viewers in presentation switch");
            }
            let mut seen = std::collections::BTreeSet::new();
            for &viewer_id in reauthorize_viewers {
                if viewer_id == 0 {
                    return Err("viewer ids must be nonzero");
                }
                if !seen.insert(viewer_id) {
                    return Err("viewer ids must be unique");
                }
            }
        }
        Ok(())
    }
}

/// Authoritative workstation presentation target (`apps` vs `desktop`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentationTarget {
    Apps,
    Desktop,
}

/// The typed session action. `restart` and `end` demand explicit flags so a
/// stray tap can never sign out a workstation; the host refuses without them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionAction {
    /// Bring the workstation up (or take control of a detached one).
    Start {},
    /// Reattach to a detached workstation as its controller.
    Resume {},
    /// Join as a viewer; a view grant suffices.
    Watch {},
    /// Continue here: take control from another controller as a different
    /// authorized paired controller, or release control when attached to the
    /// current visit. Work keeps running and viewers stay.
    Handoff {},
    /// End this device's own visit; work keeps running.
    Disconnect {},
    /// Stop and restart the workstation's applications; the PC is never
    /// rebooted.
    Restart { confirm_restart: bool },
    /// Sign the workstation out; unsaved work may be lost.
    End { confirm_end: bool },
    /// Atomically switch the live workstation presentation between approved
    /// applications and the full isolated desktop with host-enforced viewer consent.
    SwitchPresentation {
        target: PresentationTarget,
        #[serde(default)]
        disconnect_viewers: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reauthorize_viewers: Vec<u64>,
    },
}

/// The ticket a controller or viewer uses to open its `rubylight-work/1`
/// attachment. The token is opaque and never travels in a URL or log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentTicket {
    pub attachment_token: String,
    /// Optional opaque equality hint for local state across a detach. Never
    /// a credential, never echoed to the host and never written to a log.
    #[serde(
        default,
        deserialize_with = "present_resume_binding",
        skip_serializing_if = "Option::is_none"
    )]
    pub resume_binding: Option<String>,
    pub generation: u64,
    pub role: WorkRole,
    /// Opaque presentation scope the ticket covers.
    pub scope: String,
    /// Always [`WORK_ALPN`] in v1.
    pub work_alpn: String,
    pub work_port: u16,
}

/// A continuity binding must be a nonzero, lowercase, 128-bit hex value.
pub fn valid_resume_binding(binding: &str) -> bool {
    binding.len() == 32
        && binding
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && binding.bytes().any(|byte| byte != b'0')
}

/// Whether a host-confirmed presentation switch rotated the optional resume binding.
/// Hosts that never issued a binding keep legacy no-binding continuity; a present binding
/// must be well formed and rotate on every real switch.
pub fn rotated_switch_binding(previous: Option<&str>, next: Option<&str>) -> bool {
    match (previous, next) {
        (Some(previous), Some(next)) => {
            valid_resume_binding(previous) && valid_resume_binding(next) && previous != next
        }
        (None, Some(next)) => valid_resume_binding(next),
        (None, None) => true,
        (Some(_), None) => false,
    }
}

// Only an omitted field denotes a legacy host. Preserve a present but
// malformed field as an invalid marker so the client discards old handles
// while still accepting an otherwise usable, fresh session ticket.
fn present_resume_binding<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Binding {
        Marker(String),
        Malformed(serde::de::IgnoredAny),
    }
    Ok(Some(match Binding::deserialize(deserializer)? {
        Binding::Marker(value) => value,
        Binding::Malformed(_) => String::new(),
    }))
}

impl std::fmt::Debug for AttachmentTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentTicket")
            .field("generation", &self.generation)
            .field("role", &self.role)
            .field("scope", &self.scope)
            .field("work_alpn", &self.work_alpn)
            .field("work_port", &self.work_port)
            .finish_non_exhaustive()
    }
}

/// `POST /workstation/session` answers with the attachment ticket or a
/// structured refusal; the host never sends a bare HTTP error for a decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SessionReply {
    Ticket {
        request_id: u64,
        ticket: AttachmentTicket,
    },
    Refused {
        request_id: u64,
        reason: RefusalReason,
        /// Plain English the client can show as it is.
        message: String,
        /// Which sentence that is ([`crate::workstation_refusals`]), for a client
        /// that has it in its user's language. Older hosts send none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Viewers (POST)
// ---------------------------------------------------------------------------

/// `POST /workstation/viewers`: list, invite or remove viewer visits.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewersRequest {
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub operation: ViewersOperation,
}

impl std::fmt::Debug for ViewersRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewersRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl ViewersRequest {
    /// Bounds and shape rules checked before any decision.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_required_attachment(&self.attachment, self.generation, self.request_id)?;
        match &self.operation {
            ViewersOperation::List {} => Ok(()),
            ViewersOperation::Invite { device }
                if device.is_empty()
                    || device.len() > 256
                    || device.chars().any(char::is_control) =>
            {
                Err("the invitee device id is empty, too long or carries control characters")
            }
            ViewersOperation::Invite { .. } => Ok(()),
            ViewersOperation::Remove { viewer } if *viewer == 0 => {
                Err("the viewer visit id must be nonzero")
            }
            ViewersOperation::Remove { .. } => Ok(()),
        }
    }
}

/// Viewer visits are exact: `remove` names the one visit id, never a device or
/// a wildcard.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ViewersOperation {
    List {},
    /// Invite one paired device as a viewer of the shared presentation.
    /// Send the opaque handle supplied in this attachment's list. Hosts
    /// also accept the legacy opaque Work key from older clients.
    Invite {
        device: String,
    },
    /// End exactly this visit; the device's grant is untouched.
    Remove {
        viewer: u64,
    },
}

impl std::fmt::Debug for ViewersOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::List {} => f.write_str("List"),
            Self::Invite { .. } => f.debug_struct("Invite").finish_non_exhaustive(),
            Self::Remove { viewer } => f.debug_struct("Remove").field("viewer", viewer).finish(),
        }
    }
}

/// One live viewer visit. `visit` identifies it for `remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerEntry {
    /// This browser may return but has no active desktop connection.
    #[serde(default, skip_serializing_if = "is_false")]
    pub away: bool,
    pub visit: u64,
    pub role: WorkRole,
    pub device: String,
    pub since_unix_ms: u64,
}

/// One eligible, paired device. Only the name is for display. A handle
/// expires with the controller attachment or the target's saved grant.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerInvitee {
    pub device: String,
    pub name: String,
    #[serde(default)]
    pub invited: bool,
}

impl std::fmt::Debug for ViewerInvitee {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewerInvitee")
            .field("invited", &self.invited)
            .finish_non_exhaustive()
    }
}

/// The full viewer listing after a `list`, `invite` or `remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewers {
    pub revision: u64,
    pub generation: u64,
    pub request_id: u64,
    pub viewers: Vec<ViewerEntry>,
    /// Present only for the controller. An empty list means no eligible
    /// device is available. Older hosts omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invitees: Option<Vec<ViewerInvitee>>,
}

// ---------------------------------------------------------------------------
// Displays (POST)
// ---------------------------------------------------------------------------

/// `POST /workstation/displays`: read, apply or match the workstation's
/// display arrangement. Device names and hardware identifiers stay on the PC.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplaysRequest {
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub operation: DisplaysOperation,
}

impl std::fmt::Debug for DisplaysRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplaysRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl DisplaysRequest {
    /// Bounds and shape rules checked before any decision. Geometry, scale,
    /// orientation, overlap and the primary designator are checked fully by
    /// the pure projection against the saved display model.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_required_attachment(&self.attachment, self.generation, self.request_id)?;
        match &self.operation {
            DisplaysOperation::Get {} => Ok(()),
            DisplaysOperation::Apply { displays, .. }
                if displays.is_empty() || displays.len() > crate::workspace::MAX_DISPLAYS =>
            {
                Err("the display list is empty or over the limit")
            }
            DisplaysOperation::Apply { .. } => Ok(()),
            DisplaysOperation::MatchClient { preferred } => {
                if !(crate::workspace::MIN_DISPLAY_DIMENSION
                    ..=crate::workspace::MAX_DISPLAY_DIMENSION)
                    .contains(&preferred.width)
                    || !(crate::workspace::MIN_DISPLAY_DIMENSION
                        ..=crate::workspace::MAX_DISPLAY_DIMENSION)
                        .contains(&preferred.height)
                {
                    return Err("the client display size is outside allowed bounds");
                }
                if !(1_000..=1_000_000).contains(&preferred.refresh_millihz) {
                    return Err("the client refresh rate is outside allowed bounds");
                }
                Ok(())
            }
        }
    }
}

/// `apply` writes the whole canonical display list the worker pins; the
/// request is strict so an unknown field fails loudly. `match_client` asks
/// the host to choose a display matching the client's panel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DisplaysOperation {
    Get {},
    Apply {
        expected_revision: u64,
        displays: Vec<crate::workspace::Display>,
    },
    MatchClient {
        preferred: ClientDisplay,
    },
}

/// The client's panel, for `match_client`; the host stays in charge of what
/// it configures and reports the result in the reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientDisplay {
    pub width: u32,
    pub height: u32,
    pub refresh_millihz: u32,
    pub hdr: bool,
}

/// One workstation display as the route reports it, in virtual desktop
/// coordinates. The response ignores fields a newer host adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkDisplay {
    /// Nonzero opaque display identifier.
    pub id: u64,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_pct: u16,
    #[serde(default)]
    pub orientation: WorkOrientation,
    #[serde(default)]
    pub primary: bool,
}

impl From<crate::workspace::Display> for WorkDisplay {
    fn from(display: crate::workspace::Display) -> Self {
        Self {
            id: display.id,
            x: display.x,
            y: display.y,
            width: display.width,
            height: display.height,
            scale_pct: display.scale_pct,
            orientation: display.orientation.into(),
            primary: display.primary,
        }
    }
}

/// The workstation's current display arrangement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Displays {
    pub revision: u64,
    pub generation: u64,
    pub request_id: u64,
    pub displays: Vec<WorkDisplay>,
}

// ---------------------------------------------------------------------------
// Apps (POST)
// ---------------------------------------------------------------------------

/// `POST /workstation/apps`: list, launch, move between presentations or
/// close the window of one workstation application. No titles or PIDs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsRequest {
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub operation: AppsOperation,
}

impl std::fmt::Debug for AppsRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppsRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl AppsRequest {
    /// Bounds and shape rules checked before any decision.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_required_attachment(&self.attachment, self.generation, self.request_id)?;
        match &self.operation {
            AppsOperation::List {} => Ok(()),
            AppsOperation::Launch { app_id } | AppsOperation::CloseWindow { app_id }
                if *app_id == 0 =>
            {
                Err("the application id must be nonzero")
            }
            AppsOperation::Launch { .. } | AppsOperation::CloseWindow { .. } => Ok(()),
            AppsOperation::Transfer {
                app_id,
                presentation,
            } if *app_id == 0 || *presentation == 0 => {
                Err("the application and presentation ids must be nonzero")
            }
            AppsOperation::Transfer { .. } => Ok(()),
        }
    }
}

/// `launch` and `transfer` take the opaque catalog app id the workspaces
/// sync exposes; nothing here names an executable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppsOperation {
    List {},
    Launch {
        app_id: u64,
    },
    /// Move an app's window to another presentation of the same workstation.
    Transfer {
        app_id: u64,
        presentation: u64,
    },
    /// Close the app's window; the app itself may keep running headless.
    CloseWindow {
        app_id: u64,
    },
}

/// One workstation application's current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkApp {
    pub app_id: u64,
    pub state: AppState,
    /// The presentation the app's window is on, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<u64>,
}

/// The full application listing after any app operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apps {
    pub revision: u64,
    pub generation: u64,
    pub request_id: u64,
    pub apps: Vec<WorkApp>,
}

// ---------------------------------------------------------------------------
// Manage (POST)
// ---------------------------------------------------------------------------

/// `POST /workstation/manage`: processes, peripherals and the terminal.
/// Process summaries carry a PID with its creation time so a recycled PID is
/// never mistaken for the old process; nothing names a process or file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManageRequest {
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub operation: ManageOperation,
}

impl std::fmt::Debug for ManageRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManageRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl ManageRequest {
    /// Bounds and shape rules checked before any decision.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_required_attachment(&self.attachment, self.generation, self.request_id)?;
        match &self.operation {
            ManageOperation::ListProcesses {}
            | ManageOperation::ListPeripherals {}
            | ManageOperation::OpenTerminal {} => Ok(()),
            ManageOperation::TerminateProcess {
                pid,
                created_unix_ms,
            } if *pid == 0 || *created_unix_ms == 0 => {
                Err("terminate_process needs the PID and its start time")
            }
            ManageOperation::TerminateProcess { .. } => Ok(()),
            ManageOperation::AttachPeripheral { peripheral }
            | ManageOperation::DetachPeripheral { peripheral }
                if *peripheral == 0 =>
            {
                Err("the peripheral id must be nonzero")
            }
            ManageOperation::AttachPeripheral { .. } | ManageOperation::DetachPeripheral { .. } => {
                Ok(())
            }
        }
    }
}

/// `terminate_process` verifies the process start time before acting, so a
/// recycled PID cannot be terminated by mistake.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManageOperation {
    ListProcesses {},
    TerminateProcess {
        pid: u32,
        created_unix_ms: u64,
    },
    ListPeripherals {},
    AttachPeripheral {
        peripheral: u64,
    },
    DetachPeripheral {
        peripheral: u64,
    },
    /// Open a terminal inside the workstation; needs the separate `terminal`
    /// grant on top of control.
    OpenTerminal {},
}

/// One workstation process: identity for verification, never a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessSummary {
    pub pid: u32,
    pub created_unix_ms: u64,
    pub kind: ProcessKind,
}

/// One peripheral the host knows about and whether it is attached now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeripheralSummary {
    pub id: u64,
    pub class: PeripheralClass,
    pub attached: bool,
}

/// The terminal the workstation opened, present after `open_terminal` and
/// while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSummary {
    pub app_id: u64,
    pub since_unix_ms: u64,
}

/// The full manage state after any manage operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manage {
    pub revision: u64,
    pub generation: u64,
    pub request_id: u64,
    pub processes: Vec<ProcessSummary>,
    pub peripherals: Vec<PeripheralSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalSummary>,
}

// ---------------------------------------------------------------------------
// Browser (POST)
// ---------------------------------------------------------------------------

/// `POST /workstation/browser`: issue or revoke an explicit, expiring browser
/// attach grant. Distinct from `/play` and `/guest`; it never launches a game
/// and never takes a guest seat.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserRequest {
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub operation: BrowserOperation,
}

impl std::fmt::Debug for BrowserRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl BrowserRequest {
    /// Bounds and shape rules checked before any decision.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_required_attachment(&self.attachment, self.generation, self.request_id)?;
        match &self.operation {
            BrowserOperation::Issue { seconds }
                if !(MIN_BROWSER_SECONDS..=MAX_BROWSER_SECONDS).contains(seconds) =>
            {
                Err("the browser grant lifetime is outside allowed bounds")
            }
            BrowserOperation::Issue { .. } => Ok(()),
            BrowserOperation::Revoke { token }
                if token.is_empty()
                    || token.len() > MAX_ATTACHMENT_BYTES
                    || token.chars().any(char::is_control) =>
            {
                Err("the browser grant token is empty, too long or carries control characters")
            }
            BrowserOperation::Revoke { .. } => Ok(()),
        }
    }
}

/// `issue` creates one grant and answers its token exactly once, like a guest
/// invite; `revoke` ends an existing grant by its token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum BrowserOperation {
    Issue { seconds: u32 },
    Revoke { token: String },
}

impl std::fmt::Debug for BrowserOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Issue { seconds } => f.debug_struct("Issue").field("seconds", seconds).finish(),
            Self::Revoke { .. } => f.debug_struct("Revoke").finish_non_exhaustive(),
        }
    }
}

/// One live browser attach grant, without its token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserGrantSummary {
    pub expires_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_unix_ms: Option<u64>,
}

/// A freshly issued browser attach grant; the token is answered only once.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserGrant {
    pub token: String,
    pub expires_unix_ms: u64,
}

impl std::fmt::Debug for BrowserGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserGrant")
            .field("expires_unix_ms", &self.expires_unix_ms)
            .finish_non_exhaustive()
    }
}

/// The browser grants state after an `issue` or `revoke`. `issued` carries the
/// new grant only on the `issue` that created it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Browser {
    pub revision: u64,
    pub generation: u64,
    pub request_id: u64,
    pub grants: Vec<BrowserGrantSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued: Option<BrowserGrant>,
}

// ---------------------------------------------------------------------------
// Files (POST) — Authenticated shared-folder enumeration & bounded browsing
// ---------------------------------------------------------------------------

fn is_safe_entry_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > MAX_FILE_NAME_BYTES
        || matches!(name, "." | "..")
        || name.ends_with(['.', ' '])
        || name.chars().any(|ch| {
            matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || ch.is_control()
        })
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    !(matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        }))
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `POST /workstation/files`: authenticated shared-folder enumeration, bounded
/// directory browsing, metadata lookup, and upload destination preparation.
/// Operates exclusively on opaque share/entry identifiers; zero OS paths ever
/// cross this route.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesRequest {
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub operation: FilesOperation,
}

impl std::fmt::Debug for FilesRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesRequest")
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl FilesRequest {
    /// Bounds and shape rules checked before any decision.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_required_attachment(&self.attachment, self.generation, self.request_id)?;
        match &self.operation {
            FilesOperation::ListShares {} => Ok(()),
            FilesOperation::ListDirectory {
                share,
                parent_entry,
                cursor,
            } => {
                if *share == 0 {
                    return Err("the share id must be nonzero");
                }
                if *parent_entry == Some(0) {
                    return Err("the parent entry id must be nonzero");
                }
                if let Some(cursor) = cursor
                    && (cursor.is_empty()
                        || cursor.len() > MAX_FILE_CURSOR_BYTES
                        || cursor.chars().any(char::is_control))
                {
                    return Err(
                        "the directory cursor is empty, too long or carries control characters",
                    );
                }
                Ok(())
            }
            FilesOperation::Stat { share, entry } => {
                if *share == 0 || *entry == 0 {
                    return Err("the share and entry ids must be nonzero");
                }
                Ok(())
            }
            FilesOperation::PrepareUpload {
                share,
                parent_entry,
                name,
                size,
                sha256,
            } => {
                if *share == 0 {
                    return Err("the share id must be nonzero");
                }
                if *parent_entry == Some(0) {
                    return Err("the parent entry id must be nonzero");
                }
                if !is_safe_entry_name(name) {
                    return Err("the upload filename is invalid");
                }
                if *size > MAX_FILE_SIZE_BYTES {
                    return Err("the upload size exceeds the 16 GiB limit");
                }
                if !is_valid_sha256_hex(sha256) {
                    return Err("the upload sha256 must be 64 hexadecimal characters");
                }
                Ok(())
            }
        }
    }
}

/// Strictly typed shared-folder file operations using opaque host identifiers.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilesOperation {
    /// List administrator-approved shared folders exposed to this session.
    ListShares {},
    /// List one bounded page of entries inside `share` (share root when `parent_entry` is `None`).
    ListDirectory {
        share: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_entry: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// Inspect opaque metadata for one entry inside `share`.
    Stat { share: u64, entry: u64 },
    /// Reserve an opaque upload destination inside a writable `share` for use
    /// with `RWBN` kind `11` (`DirectFile`) and `RWFT`.
    PrepareUpload {
        share: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_entry: Option<u64>,
        name: String,
        size: u64,
        sha256: String,
    },
}

impl std::fmt::Debug for FilesOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ListShares {} => f.debug_struct("ListShares").finish(),
            Self::ListDirectory {
                share,
                parent_entry,
                cursor,
            } => f
                .debug_struct("ListDirectory")
                .field("share", share)
                .field("parent_entry", parent_entry)
                .field("has_cursor", &cursor.is_some())
                .finish_non_exhaustive(),
            Self::Stat { share, entry } => f
                .debug_struct("Stat")
                .field("share", share)
                .field("entry", entry)
                .finish(),
            Self::PrepareUpload {
                share,
                parent_entry,
                size,
                ..
            } => f
                .debug_struct("PrepareUpload")
                .field("share", share)
                .field("parent_entry", parent_entry)
                .field("size", size)
                .finish_non_exhaustive(),
        }
    }
}

/// One administrator-approved shared folder; exposes only its opaque `share_id`,
/// display label, and read-only policy — never a host OS path.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareSummary {
    pub share_id: u64,
    pub name: String,
    #[serde(default)]
    pub read_only: bool,
}

impl ShareSummary {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.share_id == 0 {
            return Err("the share id must be nonzero");
        }
        if self.name.is_empty()
            || self.name.len() > MAX_FILE_NAME_BYTES
            || self
                .name
                .chars()
                .any(|ch| matches!(ch, '/' | '\\') || ch.is_control())
        {
            return Err("the share name is invalid");
        }
        Ok(())
    }
}

impl std::fmt::Debug for ShareSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareSummary")
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

/// One file or directory entry inside an approved shared folder; carries only
/// opaque identifiers, display basename, and integrity metadata — never an OS path.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntrySummary {
    pub entry_id: u64,
    pub name: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub modified_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl FileEntrySummary {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.entry_id == 0 {
            return Err("the file entry id must be nonzero");
        }
        if !is_safe_entry_name(&self.name) {
            return Err("the file entry name is invalid");
        }
        if self.size > MAX_FILE_SIZE_BYTES {
            return Err("the file entry size exceeds the 16 GiB limit");
        }
        if let Some(sha) = &self.sha256
            && !is_valid_sha256_hex(sha)
        {
            return Err("the file entry sha256 must be 64 hexadecimal characters");
        }
        Ok(())
    }
}

impl std::fmt::Debug for FileEntrySummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileEntrySummary")
            .field("is_dir", &self.is_dir)
            .field("size", &self.size)
            .field("modified_unix_ms", &self.modified_unix_ms)
            .finish_non_exhaustive()
    }
}

/// Host-issued upload reservation returned by `FilesOperation::PrepareUpload`
/// for binding a direct upload over `RWBN` kind `11` (`DirectFile`). Carries
/// the canonical selection IDs (`share_id`, `source_id`, `destination_id`,
/// `version`, `policy_revision`) committed in the `RWBN` kind `11` HMAC tag.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedUpload {
    pub share_id: u64,
    pub source_id: u64,
    pub destination_id: u64,
    pub version: u64,
    pub policy_revision: u64,
}

impl PreparedUpload {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.share_id == 0
            || self.source_id == 0
            || self.destination_id == 0
            || self.version == 0
            || self.policy_revision == 0
        {
            return Err("the prepared upload reservation carries a zero identifier");
        }
        Ok(())
    }
}

impl std::fmt::Debug for PreparedUpload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedUpload")
            .field("policy_revision", &self.policy_revision)
            .finish_non_exhaustive()
    }
}

/// Response to `POST /workstation/files`. Carries the host's live shared-folder
/// `policy_revision` alongside the requested share/directory/entry projection.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesReply {
    pub revision: u64,
    pub generation: u64,
    pub request_id: u64,
    #[serde(default)]
    pub policy_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<FileEntrySummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<FileEntrySummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<PreparedUpload>,
}

impl FilesReply {
    /// Validate every projected share, entry, cursor, and upload reservation
    /// before exposing it to Nightjar UI or file transfer code.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.policy_revision == 0 {
            return Err("the files reply policy_revision must be nonzero");
        }
        for share in &self.shares {
            share.validate()?;
        }
        for entry in &self.entries {
            entry.validate()?;
        }
        if let Some(entry) = &self.entry {
            entry.validate()?;
        }
        if let Some(cursor) = &self.next_cursor
            && (cursor.is_empty()
                || cursor.len() > MAX_FILE_CURSOR_BYTES
                || cursor.chars().any(char::is_control))
        {
            return Err("the reply cursor is empty, too long or carries control characters");
        }
        if let Some(upload) = &self.upload {
            upload.validate()?;
            if upload.policy_revision != self.policy_revision {
                return Err("the prepared upload policy_revision does not match the reply");
            }
        }
        Ok(())
    }
}

impl std::fmt::Debug for FilesReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesReply")
            .field("revision", &self.revision)
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("policy_revision", &self.policy_revision)
            .field("shares", &self.shares)
            .field("entries", &self.entries)
            .field("has_next_cursor", &self.next_cursor.is_some())
            .field("entry", &self.entry)
            .field("upload", &self.upload)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// Every response fixture parses into its type, reserializes to the same
    /// JSON, and stays readable with unknown fields and unknown enum values.
    fn round_trip<T: for<'de> Deserialize<'de> + Serialize + PartialEq + std::fmt::Debug>(
        name: &str,
    ) -> T {
        let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(!text.contains('\r'), "{name}.json must use LF");
        let expected: Value = serde_json::from_str(&text).unwrap();
        let typed: T =
            serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(serde_json::to_value(&typed).unwrap(), expected, "{name}");
        let again: T = serde_json::from_value(serde_json::to_value(&typed).unwrap()).unwrap();
        assert_eq!(again, typed, "{name}");
        typed
    }

    #[test]
    fn paths_and_constants_match_the_reservation() {
        assert_eq!(
            (
                STATUS_PATH,
                SESSION_PATH,
                VIEWERS_PATH,
                DISPLAYS_PATH,
                APPS_PATH,
                MANAGE_PATH,
                BROWSER_PATH,
                FILES_PATH,
                WORK_ALPN,
                MAX_REQUEST_BYTES,
            ),
            (
                "/workstation/status",
                "/workstation/session",
                "/workstation/viewers",
                "/workstation/displays",
                "/workstation/apps",
                "/workstation/manage",
                "/workstation/browser",
                "/workstation/files",
                "rubylight-work/1",
                16 * 1024,
            )
        );
        assert_eq!(
            crate::feature::WORKSTATION_CONTROL,
            "workstation.control.v1"
        );
    }

    #[test]
    fn status_fixture_round_trips_and_tolerates_additions() {
        let status: Status = round_trip("workstation_status");
        assert_eq!(status.phase, WorkPhase::Active);
        assert!(status.ready);
        assert_eq!(status.controller.as_ref().unwrap().role, WorkRole::Control);
        assert_eq!(status.viewers.len(), 1);
        assert_eq!(
            status.caller.peripherals,
            [PeripheralClass::Playback, PeripheralClass::Microphone]
        );
        assert!(!status.caller.has_security_key());
        assert!(!status.capabilities.security_key);
        assert_eq!(status.telemetry.unwrap().bitrate_kbps, 45000);
        // A newer host's fields and enum values are ignored, not failures.
        let mut value: Value =
            serde_json::from_str(include_str!("../tests/fixtures/workstation_status.json"))
                .unwrap();
        value["phase"] = json!("warming");
        value["controller"]["media"] = json!(true);
        value["caller"]["peripherals"]
            .as_array_mut()
            .unwrap()
            .push(json!("trackball"));
        let newer: Status = serde_json::from_value(value).unwrap();
        assert_eq!(newer.phase, WorkPhase::Unknown);
        assert_eq!(
            newer.caller.peripherals.last(),
            Some(&PeripheralClass::Unknown)
        );
    }

    #[test]
    fn security_key_peripheral_and_capabilities_are_additive_and_default_false() {
        assert_eq!(
            serde_json::to_value(PeripheralClass::SecurityKey).unwrap(),
            json!("security_key")
        );
        assert_eq!(
            serde_json::from_value::<PeripheralClass>(json!("security_key")).unwrap(),
            PeripheralClass::SecurityKey
        );

        let mut value: Value =
            serde_json::from_str(include_str!("../tests/fixtures/workstation_status.json"))
                .unwrap();
        // Legacy payload without `capabilities` defaults to `security_key: false`.
        let legacy: Status = serde_json::from_value(value.clone()).unwrap();
        assert!(!legacy.capabilities.security_key);
        assert!(!legacy.caller.has_security_key());
        assert!(
            serde_json::to_value(&legacy)
                .unwrap()
                .get("capabilities")
                .is_none()
        );

        // Additive payload with `security_key` peripheral and capability round-trips.
        value["caller"]["peripherals"]
            .as_array_mut()
            .unwrap()
            .push(json!("security_key"));
        value["capabilities"] = json!({"security_key": true});
        let upgraded: Status = serde_json::from_value(value.clone()).unwrap();
        assert!(upgraded.capabilities.security_key);
        assert!(upgraded.caller.has_security_key());
        assert_eq!(serde_json::to_value(&upgraded).unwrap(), value);

        // New additive capability flags omit when false and round-trip when true,
        // keeping `security_key: false` omitted when unverified.
        value["capabilities"] = json!({
            "wheel_input": true,
            "pen_input": true,
            "clipboard_image": true,
            "files_download": true,
            "multi_app": true,
            "microphone": true,
            "desktop_presentation": true,
            "window_end": true,
            "match_screen": true,
            "browser_code_expiry": true,
            "desktop_press_refused": true,
            "video_limits": {"profile": "custom", "target_fps": 60, "target_bitrate_kbps": 28000}
        });
        let full: Status = serde_json::from_value(value.clone()).unwrap();
        assert!(!full.capabilities.security_key);
        assert!(full.capabilities.wheel_input);
        assert!(full.capabilities.pen_input);
        assert!(full.capabilities.clipboard_image);
        assert!(full.capabilities.files_download);
        assert!(full.capabilities.multi_app);
        assert!(full.capabilities.microphone);
        assert!(full.capabilities.desktop_presentation);
        assert!(full.capabilities.window_end);
        assert!(full.capabilities.desktop_press_refused);
        assert_eq!(full.capabilities.video_limits.unwrap().target_fps, 60);
        assert!(upgraded.capabilities.video_limits.is_none());
        assert!(!upgraded.capabilities.desktop_press_refused);
        assert!(full.capabilities.match_screen);
        assert!(
            full.capabilities.browser_code_expiry && !upgraded.capabilities.browser_code_expiry
        );
        assert!(!full.capabilities.is_empty());
        assert_eq!(serde_json::to_value(&full).unwrap(), value);
    }

    #[test]
    fn session_replies_round_trip_and_refusals_carry_their_reason() {
        let ticket: SessionReply = round_trip("workstation_session_ticket");
        let SessionReply::Ticket { request_id, ticket } = &ticket else {
            panic!("expected a ticket");
        };
        assert_eq!(*request_id, 3);
        assert_eq!(ticket.work_alpn, WORK_ALPN);
        assert_eq!(ticket.role, WorkRole::Control);
        assert!(!format!("{ticket:?}").contains("opaque-attachment"));
        assert!(ticket.resume_binding.is_none());
        let mut current = ticket.clone();
        let marker = "fee1471200c4413891d90e8c64980b17";
        current.resume_binding = Some(marker.into());
        let json = serde_json::to_string(&current).unwrap();
        assert_eq!(
            serde_json::from_str::<AttachmentTicket>(&json).unwrap(),
            current
        );
        assert!(!format!("{current:?}").contains(marker));
        for invalid in [json!(null), json!(false), json!(42), json!([]), json!({})] {
            let mut value = serde_json::to_value(ticket).unwrap();
            value["resume_binding"] = invalid;
            let decoded = serde_json::from_value::<AttachmentTicket>(value).unwrap();
            assert_eq!(decoded.resume_binding.as_deref(), Some(""));
        }
        let refused: SessionReply = round_trip("workstation_session_refused");
        let SessionReply::Refused {
            request_id,
            reason,
            message,
            code,
        } = &refused
        else {
            panic!("expected a refusal");
        };
        assert_eq!((*request_id, *reason), (3, RefusalReason::ConfirmRequired));
        assert_eq!(
            code.as_deref(),
            crate::workstation_refusals::code_for(message)
        );
        assert_eq!(code.as_deref(), Some("confirm_end"));
        // An older host's refusal has no code.
        let mut older = serde_json::to_value(&refused).unwrap();
        older.as_object_mut().unwrap().remove("code");
        assert!(matches!(
            serde_json::from_value(older).unwrap(),
            SessionReply::Refused { code: None, .. }
        ));
        // A newer host's reply shape still decodes, never fails.
        let newer: SessionReply = serde_json::from_value(json!({
            "result": "ticket",
            "request_id": 3,
            "ticket": {"attachment_token": "t", "generation": 2, "role": "control",
                "scope": "s", "work_alpn": "rubylight-work/1", "work_port": 47991,
                "future": true},
            "future": true
        }))
        .unwrap();
        assert!(matches!(newer, SessionReply::Ticket { .. }));
        let unknown: SessionReply =
            serde_json::from_value(json!({"result": "queued", "request_id": 3})).unwrap();
        assert_eq!(unknown, SessionReply::Unknown);
    }

    #[test]
    fn viewers_displays_apps_manage_and_browser_fixtures_round_trip() {
        let viewers: Viewers = round_trip("workstation_viewers");
        assert_eq!(viewers.viewers[0].visit, 9);
        let displays: Displays = round_trip("workstation_displays");
        assert_eq!(displays.displays.len(), 2);
        assert_eq!(displays.displays[1].orientation, WorkOrientation::Portrait);
        let apps: Apps = round_trip("workstation_apps");
        assert_eq!(apps.apps[0].state, AppState::Running);
        assert!(apps.apps[1].presentation.is_none());
        let manage: Manage = round_trip("workstation_manage");
        assert_eq!(manage.processes[0].kind, ProcessKind::App);
        assert_eq!(manage.peripherals[0].class, PeripheralClass::Playback);
        assert_eq!(manage.terminal.unwrap().app_id, 404);
        let browser: Browser = round_trip("workstation_browser");
        assert_eq!(browser.grants.len(), 1);
        let issued = browser.issued.as_ref().unwrap();
        assert_eq!(issued.expires_unix_ms, 1792476000000);
        assert!(!format!("{issued:?}").contains("opaque-browser-token"));
    }

    #[test]
    fn responses_ignore_unknown_fields_and_unknown_enum_values() {
        let mut viewers: Value =
            serde_json::from_str(include_str!("../tests/fixtures/workstation_viewers.json"))
                .unwrap();
        viewers["viewers"][0]["focus"] = json!(true);
        viewers["extra"] = json!("later");
        let parsed: Viewers = serde_json::from_value(viewers).unwrap();
        assert_eq!(parsed.viewers.len(), 2);
        let mut manage: Value =
            serde_json::from_str(include_str!("../tests/fixtures/workstation_manage.json"))
                .unwrap();
        manage["processes"][0]["kind"] = json!("service");
        manage["peripherals"][0]["class"] = json!("steering");
        let parsed: Manage = serde_json::from_value(manage).unwrap();
        assert_eq!(parsed.processes[0].kind, ProcessKind::Unknown);
        assert_eq!(parsed.peripherals[0].class, PeripheralClass::Unknown);
        let mut displays: Value =
            serde_json::from_str(include_str!("../tests/fixtures/workstation_displays.json"))
                .unwrap();
        displays["displays"][0]["orientation"] = json!("upside_down");
        let parsed: Displays = serde_json::from_value(displays).unwrap();
        assert_eq!(parsed.displays[0].orientation, WorkOrientation::Unknown);
    }

    #[test]
    fn requests_are_strict_and_reject_unknown_fields_and_operations() {
        let session = json!({"generation": 1, "request_id": 1, "expected_generation": 0,
            "expected_revision": 0, "action": {"action": "end", "confirm_end": true}});
        let parsed: SessionRequest = serde_json::from_value(session.clone()).unwrap();
        assert!(parsed.attachment.is_empty());
        let mut broken = session.clone();
        broken["secret"] = json!(true);
        assert!(serde_json::from_value::<SessionRequest>(broken).is_err());
        let mut broken = session.clone();
        broken["action"]["stealth"] = json!(true);
        assert!(serde_json::from_value::<SessionRequest>(broken).is_err());
        assert!(
            serde_json::from_value::<SessionRequest>(
                json!({"generation": 1, "request_id": 1, "expected_generation": 0,
                "expected_revision": 0, "action": {"action": "reboot"}})
            )
            .is_err()
        );
        let viewers = json!({"attachment": "a", "generation": 1, "request_id": 1,
            "operation": {"op": "list"}});
        assert!(serde_json::from_value::<ViewersRequest>(viewers.clone()).is_ok());
        let mut broken = viewers;
        broken["operation"]["broadcast"] = json!(true);
        assert!(serde_json::from_value::<ViewersRequest>(broken).is_err());
        // Every route's request rejects an unknown field inside its operation,
        // and a hostile field that names a path, command or redirect is no
        // exception.
        for operation in [
            json!({"op": "invite", "device": "a", "path": "secret"}),
            json!({"op": "apply", "expected_revision": 0,
                "displays": [{"id": 1, "x": 0, "y": 0, "width": 800, "height": 600,
                    "scale_pct": 100, "primary": true}], "command": "no"}),
            json!({"op": "launch", "app_id": 1, "exe": "C:\\no.exe"}),
            json!({"op": "open_terminal", "shell": "pwsh"}),
            json!({"op": "issue", "seconds": 60, "redirect": "/play"}),
        ] {
            let mut body = json!({"attachment": "a", "generation": 1, "request_id": 1});
            body["operation"] = operation;
            assert!(serde_json::from_value::<ViewersRequest>(body.clone()).is_err());
            assert!(serde_json::from_value::<DisplaysRequest>(body.clone()).is_err());
            assert!(serde_json::from_value::<AppsRequest>(body.clone()).is_err());
            assert!(serde_json::from_value::<ManageRequest>(body.clone()).is_err());
            assert!(serde_json::from_value::<BrowserRequest>(body.clone()).is_err());
        }
        // Each route accepts its own operation shape.
        assert!(
            serde_json::from_value::<ViewersRequest>(json!({
            "attachment": "a", "generation": 1, "request_id": 1,
            "operation": {"op": "invite", "device": "a"}}))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<DisplaysRequest>(json!({
            "attachment": "a", "generation": 1, "request_id": 1,
            "operation": {"op": "match_client", "preferred": {"width": 1920,
                "height": 1080, "refresh_millihz": 120000, "hdr": true}}}))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<AppsRequest>(json!({
            "attachment": "a", "generation": 1, "request_id": 1,
            "operation": {"op": "launch", "app_id": 1}}))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<ManageRequest>(json!({
            "attachment": "a", "generation": 1, "request_id": 1,
            "operation": {"op": "open_terminal"}}))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<BrowserRequest>(json!({
            "attachment": "a", "generation": 1, "request_id": 1,
            "operation": {"op": "issue", "seconds": 60}}))
            .is_ok()
        );
    }

    #[test]
    fn validation_bounds_the_envelope_and_operation_values() {
        let base = SessionRequest {
            attachment: String::new(),
            generation: 1,
            request_id: 1,
            expected_generation: 0,
            expected_revision: 0,
            action: SessionAction::Start {},
        };
        assert_eq!(base.validate(), Ok(()));
        let mut broken = base.clone();
        broken.attachment = "a".repeat(MAX_ATTACHMENT_BYTES + 1);
        assert!(broken.validate().is_err());
        let mut broken = base.clone();
        broken.generation = 0;
        assert!(broken.validate().is_err());
        let mut broken = base.clone();
        broken.request_id = 0;
        assert!(broken.validate().is_err());
        let mut broken = base.clone();
        broken.action = SessionAction::End { confirm_end: true };
        assert!(broken.validate().is_err(), "end must name its attachment");
        broken.attachment = "opaque".into();
        assert_eq!(broken.validate(), Ok(()));

        let handoff = SessionRequest {
            attachment: String::new(),
            generation: 2,
            request_id: 1,
            expected_generation: 2,
            expected_revision: 3,
            action: SessionAction::Handoff {},
        };
        assert_eq!(
            handoff.validate(),
            Ok(()),
            "Continue here needs no attachment"
        );
        let release = SessionRequest {
            attachment: "opaque".into(),
            ..handoff.clone()
        };
        assert_eq!(
            release.validate(),
            Ok(()),
            "caller release keeps its attachment"
        );

        let manage = ManageRequest {
            attachment: "a".into(),
            generation: 1,
            request_id: 1,
            operation: ManageOperation::TerminateProcess {
                pid: 0,
                created_unix_ms: 1,
            },
        };
        assert!(manage.validate().is_err());
        let browser = BrowserRequest {
            attachment: "a".into(),
            generation: 1,
            request_id: 1,
            operation: BrowserOperation::Issue { seconds: 30 },
        };
        assert!(browser.validate().is_err());
        let browser = BrowserRequest {
            attachment: "a".into(),
            generation: 1,
            request_id: 1,
            operation: BrowserOperation::Issue { seconds: 60 },
        };
        assert_eq!(browser.validate(), Ok(()));
        let displays = DisplaysRequest {
            attachment: "a".into(),
            generation: 1,
            request_id: 1,
            operation: DisplaysOperation::MatchClient {
                preferred: ClientDisplay {
                    width: 100,
                    height: 200,
                    refresh_millihz: 60000,
                    hdr: false,
                },
            },
        };
        assert!(displays.validate().is_err());
    }

    #[test]
    fn viewer_choices_are_additive_and_opaque() {
        let old = serde_json::json!({"revision":4,"generation":2,"request_id":3,"viewers":[]});
        let mut list: Viewers = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(list.invitees, None);
        assert_eq!(serde_json::to_value(&list).unwrap(), old);
        list.invitees = Some(vec![]);
        assert_eq!(
            serde_json::to_value(&list).unwrap()["invitees"],
            serde_json::json!([])
        );
        let device = "private-invitation-handle".to_owned();
        list.invitees = Some(vec![ViewerInvitee {
            device: device.clone(),
            name: "Tablet".into(),
            invited: false,
        }]);
        let encoded = serde_json::to_value(&list).unwrap();
        assert_eq!(encoded["invitees"][0]["device"], device);
        assert_eq!(serde_json::from_value::<Viewers>(encoded).unwrap(), list);
        assert!(!format!("{list:?}").contains(&device));
        let invite = ViewersOperation::Invite {
            device: device.clone(),
        };
        assert!(!format!("{invite:?}").contains(&device));
    }

    #[test]
    fn debug_forms_never_print_tokens() {
        let request = SessionRequest {
            attachment: "opaque-private-attachment".into(),
            generation: 2,
            request_id: 3,
            expected_generation: 2,
            expected_revision: 7,
            action: SessionAction::Disconnect {},
        };
        assert!(!format!("{request:?}").contains("opaque-private-attachment"));
        let ticket = AttachmentTicket {
            resume_binding: None,
            attachment_token: "opaque-private-attachment".into(),
            generation: 2,
            role: WorkRole::Control,
            scope: "e3f9c2a1".into(),
            work_alpn: WORK_ALPN.into(),
            work_port: 47991,
        };
        assert!(!format!("{ticket:?}").contains("opaque-private-attachment"));
        let grant = BrowserGrant {
            token: "opaque-private-attachment".into(),
            expires_unix_ms: 1,
        };
        assert!(!format!("{grant:?}").contains("opaque-private-attachment"));
        for request in [
            ViewersRequest {
                attachment: "opaque-private-attachment".into(),
                generation: 2,
                request_id: 3,
                operation: ViewersOperation::List {},
            },
            ViewersRequest {
                attachment: "opaque-private-attachment".into(),
                generation: 2,
                request_id: 3,
                operation: ViewersOperation::Invite {
                    device: "another".into(),
                },
            },
        ] {
            assert!(!format!("{request:?}").contains("opaque-private-attachment"));
        }
    }

    #[test]
    fn active_attachment_routes_reject_empty_tokens_and_control_characters() {
        assert!(
            ViewersRequest {
                attachment: String::new(),
                generation: 1,
                request_id: 1,
                operation: ViewersOperation::List {},
            }
            .validate()
            .is_err()
        );
        assert!(
            DisplaysRequest {
                attachment: String::new(),
                generation: 1,
                request_id: 1,
                operation: DisplaysOperation::Get {},
            }
            .validate()
            .is_err()
        );
        assert!(
            AppsRequest {
                attachment: String::new(),
                generation: 1,
                request_id: 1,
                operation: AppsOperation::List {},
            }
            .validate()
            .is_err()
        );
        assert!(
            ManageRequest {
                attachment: String::new(),
                generation: 1,
                request_id: 1,
                operation: ManageOperation::ListProcesses {},
            }
            .validate()
            .is_err()
        );
        assert!(
            BrowserRequest {
                attachment: String::new(),
                generation: 1,
                request_id: 1,
                operation: BrowserOperation::Issue { seconds: 60 },
            }
            .validate()
            .is_err()
        );
        assert!(
            ViewersRequest {
                attachment: "live".into(),
                generation: 1,
                request_id: 1,
                operation: ViewersOperation::Invite {
                    device: "bad\nid".into(),
                },
            }
            .validate()
            .is_err()
        );
        assert!(
            BrowserRequest {
                attachment: "live".into(),
                generation: 1,
                request_id: 1,
                operation: BrowserOperation::Revoke {
                    token: "bad\0token".into(),
                },
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn files_route_is_strict_on_requests_additive_on_replies_and_redacts_secrets() {
        let valid_sha = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
        let secret_att = "opaque-files-attachment-secret";

        for op in [
            FilesOperation::ListShares {},
            FilesOperation::ListDirectory {
                share: 10,
                parent_entry: None,
                cursor: None,
            },
            FilesOperation::ListDirectory {
                share: 10,
                parent_entry: Some(20),
                cursor: Some("page-2".into()),
            },
            FilesOperation::Stat {
                share: 10,
                entry: 30,
            },
            FilesOperation::PrepareUpload {
                share: 10,
                parent_entry: Some(20),
                name: "report.pdf".into(),
                size: 4096,
                sha256: valid_sha.into(),
            },
        ] {
            let req = FilesRequest {
                attachment: secret_att.into(),
                generation: 2,
                request_id: 5,
                operation: op,
            };
            assert_eq!(req.validate(), Ok(()));
            let debug = format!("{req:?}");
            assert!(!debug.contains(secret_att));
            assert!(!debug.contains(valid_sha));
            assert!(!debug.contains("report.pdf"));
            let json = serde_json::to_value(&req).unwrap();
            let round: FilesRequest = serde_json::from_value(json).unwrap();
            assert_eq!(round, req);
        }

        // Unknown fields (such as raw OS paths) are rejected loudly.
        for bad_json in [
            json!({"attachment": "a", "generation": 1, "request_id": 1,
                "operation": {"op": "list_shares", "path": "C:\\Users"}}),
            json!({"attachment": "a", "generation": 1, "request_id": 1,
                "operation": {"op": "list_directory", "share": 1, "path": "/etc"}}),
            json!({"attachment": "a", "generation": 1, "request_id": 1,
                "operation": {"op": "prepare_upload", "share": 1, "name": "a.txt",
                    "size": 1, "sha256": valid_sha, "os_path": "C:\\x"}}),
        ] {
            assert!(serde_json::from_value::<FilesRequest>(bad_json).is_err());
        }

        // Invalid identifiers, traversal names, reserved Windows names, oversized files, and bad digests fail validation.
        for bad_op in [
            FilesOperation::ListDirectory {
                share: 0,
                parent_entry: None,
                cursor: None,
            },
            FilesOperation::ListDirectory {
                share: 1,
                parent_entry: Some(0),
                cursor: None,
            },
            FilesOperation::ListDirectory {
                share: 1,
                parent_entry: None,
                cursor: Some(String::new()),
            },
            FilesOperation::ListDirectory {
                share: 1,
                parent_entry: None,
                cursor: Some("bad\ncursor".into()),
            },
            FilesOperation::Stat { share: 0, entry: 1 },
            FilesOperation::Stat { share: 1, entry: 0 },
            FilesOperation::PrepareUpload {
                share: 1,
                parent_entry: None,
                name: "../escape.txt".into(),
                size: 10,
                sha256: valid_sha.into(),
            },
            FilesOperation::PrepareUpload {
                share: 1,
                parent_entry: None,
                name: "NUL .txt".into(),
                size: 10,
                sha256: valid_sha.into(),
            },
            FilesOperation::PrepareUpload {
                share: 1,
                parent_entry: None,
                name: "COM¹.bin".into(),
                size: 10,
                sha256: valid_sha.into(),
            },
            FilesOperation::PrepareUpload {
                share: 1,
                parent_entry: None,
                name: "ok.bin".into(),
                size: MAX_FILE_SIZE_BYTES + 1,
                sha256: valid_sha.into(),
            },
            FilesOperation::PrepareUpload {
                share: 1,
                parent_entry: None,
                name: "ok.bin".into(),
                size: 10,
                sha256: "not-a-sha256".into(),
            },
        ] {
            let req = FilesRequest {
                attachment: "live".into(),
                generation: 1,
                request_id: 1,
                operation: bad_op,
            };
            assert!(req.validate().is_err());
        }

        // Replies ignore unknown future fields and redact names/digests in Debug.
        let reply: FilesReply = serde_json::from_value(json!({
            "revision": 4,
            "generation": 2,
            "request_id": 5,
            "policy_revision": 9,
            "shares": [{"share_id": 10, "name": "Projects", "read_only": false, "extra": true}],
            "entries": [{
                "entry_id": 42,
                "name": "secret-plan.docx",
                "is_dir": false,
                "size": 1234,
                "version": 7,
                "modified_unix_ms": 1792476000000u64,
                "sha256": valid_sha,
                "future": "ignored"
            }],
            "next_cursor": "opaque-cursor-secret-c2",
            "upload": {"share_id": 10, "source_id": 77, "destination_id": 88, "version": 1, "policy_revision": 9},
            "future_top": true
        }))
        .unwrap();
        assert!(reply.validate().is_ok());
        assert_eq!(reply.policy_revision, 9);
        assert_eq!(reply.shares.len(), 1);
        assert_eq!(reply.shares[0].share_id, 10);
        assert_eq!(reply.entries[0].entry_id, 42);
        let up = reply.upload.unwrap();
        assert_eq!((up.source_id, up.destination_id), (77, 88));
        let reply_debug = format!("{reply:?}");
        assert!(!reply_debug.contains("secret-plan.docx"));
        assert!(!reply_debug.contains(valid_sha));
        assert!(!reply_debug.contains("opaque-cursor-secret-c2"));

        // Reply validation rejects path-shaped entry names, bad share names, and zero upload IDs.
        let mut bad_entry = reply.clone();
        bad_entry.entries[0].name = "../escape.txt".into();
        assert!(bad_entry.validate().is_err());

        let mut bad_share = reply.clone();
        bad_share.shares[0].name = "C:\\Users\\secret".into();
        assert!(bad_share.validate().is_err());

        let mut bad_upload = reply.clone();
        bad_upload.upload.as_mut().unwrap().source_id = 0;
        assert!(bad_upload.validate().is_err());

        let mut zero_rev = reply.clone();
        zero_rev.policy_revision = 0;
        assert!(zero_rev.validate().is_err());

        let mut mismatch_rev = reply.clone();
        mismatch_rev.upload.as_mut().unwrap().policy_revision = reply.policy_revision + 1;
        assert!(mismatch_rev.validate().is_err());
    }

    #[test]
    fn switch_presentation_action_validates_strictly_and_round_trips() {
        let valid_desktop = SessionRequest {
            attachment: "live-att".into(),
            generation: 2,
            request_id: 9,
            expected_generation: 2,
            expected_revision: 4,
            action: SessionAction::SwitchPresentation {
                target: PresentationTarget::Desktop,
                disconnect_viewers: true,
                reauthorize_viewers: Vec::new(),
            },
        };
        assert_eq!(valid_desktop.validate(), Ok(()));
        let wire = serde_json::to_value(&valid_desktop).unwrap();
        assert_eq!(wire["action"]["action"], json!("switch_presentation"));
        assert_eq!(wire["action"]["target"], json!("desktop"));
        assert_eq!(wire["action"]["disconnect_viewers"], json!(true));
        assert!(wire["action"].get("reauthorize_viewers").is_none());
        let decoded: SessionRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded, valid_desktop);

        let valid_reauth = SessionRequest {
            action: SessionAction::SwitchPresentation {
                target: PresentationTarget::Desktop,
                disconnect_viewers: false,
                reauthorize_viewers: vec![7, 11],
            },
            ..valid_desktop.clone()
        };
        assert_eq!(valid_reauth.validate(), Ok(()));

        let valid_apps = SessionRequest {
            action: SessionAction::SwitchPresentation {
                target: PresentationTarget::Apps,
                disconnect_viewers: false,
                reauthorize_viewers: Vec::new(),
            },
            ..valid_desktop.clone()
        };
        assert_eq!(valid_apps.validate(), Ok(()));

        // Unknown fields on switch_presentation are rejected loudly.
        assert!(
            serde_json::from_value::<SessionRequest>(json!({
                "attachment": "live-att",
                "generation": 2,
                "request_id": 9,
                "expected_generation": 2,
                "expected_revision": 4,
                "action": {
                    "action": "switch_presentation",
                    "target": "desktop",
                    "disconnect_viewers": true,
                    "force": true
                }
            }))
            .is_err()
        );

        // Missing attachment, conflicting options, apps options, zero/duplicate/overflow IDs fail.
        for bad in [
            SessionRequest {
                attachment: String::new(),
                ..valid_desktop.clone()
            },
            SessionRequest {
                action: SessionAction::SwitchPresentation {
                    target: PresentationTarget::Desktop,
                    disconnect_viewers: true,
                    reauthorize_viewers: vec![7],
                },
                ..valid_desktop.clone()
            },
            SessionRequest {
                action: SessionAction::SwitchPresentation {
                    target: PresentationTarget::Apps,
                    disconnect_viewers: true,
                    reauthorize_viewers: Vec::new(),
                },
                ..valid_desktop.clone()
            },
            SessionRequest {
                action: SessionAction::SwitchPresentation {
                    target: PresentationTarget::Apps,
                    disconnect_viewers: false,
                    reauthorize_viewers: vec![7],
                },
                ..valid_desktop.clone()
            },
            SessionRequest {
                action: SessionAction::SwitchPresentation {
                    target: PresentationTarget::Desktop,
                    disconnect_viewers: false,
                    reauthorize_viewers: vec![0],
                },
                ..valid_desktop.clone()
            },
            SessionRequest {
                action: SessionAction::SwitchPresentation {
                    target: PresentationTarget::Desktop,
                    disconnect_viewers: false,
                    reauthorize_viewers: vec![7, 7],
                },
                ..valid_desktop.clone()
            },
            SessionRequest {
                action: SessionAction::SwitchPresentation {
                    target: PresentationTarget::Desktop,
                    disconnect_viewers: false,
                    reauthorize_viewers: (1..=(MAX_REAUTHORIZE_VIEWERS as u64 + 1)).collect(),
                },
                ..valid_desktop
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }
}
