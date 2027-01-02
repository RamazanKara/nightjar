//! Pure UI projection models and typed user intents for Nightjar 8.0 Workstation Mode.
//!
//! `WorkHostState` carries the live, host-verified workstation state into `nightjar-desktop-ui`
//! without coupling the UI crate to networking or platform APIs. Every interactive control in the
//! Work destination, compact stream toolbar, and confirmation dialogs emits a typed [`WorkIntent`]
//! that `nightjar-desktop` can dispatch directly to the native workstation client and runtime.

use std::collections::BTreeSet;

use rubylight_native_api::workspace::Template;

use crate::strings::en;

/// Sub-navigation destinations inside the 8.0 Work page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkTab {
    #[default]
    Overview,
    Applications,
    Displays,
    Devices,
    Files,
    Performance,
}

impl WorkTab {
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Applications,
        Self::Displays,
        Self::Devices,
        Self::Files,
        Self::Performance,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Overview => "work-tab-overview",
            Self::Applications => "work-tab-apps",
            Self::Displays => "work-tab-displays",
            Self::Devices => "work-tab-devices",
            Self::Files => "work-tab-files",
            Self::Performance => "work-tab-performance",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => en("Overview"),
            Self::Applications => en("Applications"),
            Self::Displays => en("Displays"),
            Self::Devices => en("Devices"),
            Self::Files => en("Files"),
            Self::Performance => en("Performance"),
        }
    }
}

/// Lifetime phase of the host's workstation session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkSessionPhase {
    /// Ready to start a fresh workstation session.
    #[default]
    Idle,
    /// Checking host readiness, provider health, and isolation boundaries.
    Checking,
    /// Starting the workstation provider and verifying the first frame.
    Starting,
    /// A verified workstation is running with an active attachment.
    Active,
    /// Work keeps running on the host with no controller attached; ready to resume.
    Detached,
    /// Isolation or authorization was lost; recovery is required before delivery resumes.
    Blocked,
    /// The workstation was signed out.
    Ended,
}

/// How a member participates in the workstation session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkRole {
    #[default]
    None,
    Control,
    Viewer,
}

/// How the workstation is presented on this client.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PresentationMode {
    #[default]
    Desktop,
    AppWindows,
    SingleMonitor {
        display_id: u64,
    },
}

/// Peripheral device classes that must be explicitly granted one class at a time on the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PeripheralClass {
    Playback,
    Microphone,
    Webcam,
    Printer,
    Usb,
    Tablet,
    SecurityKey,
}

impl PeripheralClass {
    pub const ALL: [Self; 7] = [
        Self::Playback,
        Self::Microphone,
        Self::Webcam,
        Self::Printer,
        Self::Usb,
        Self::Tablet,
        Self::SecurityKey,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Playback => "playback",
            Self::Microphone => "microphone",
            Self::Webcam => "webcam",
            Self::Printer => "printer",
            Self::Usb => "usb",
            Self::Tablet => "tablet",
            Self::SecurityKey => "security_key",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Playback => en("Audio playback"),
            Self::Microphone => en("Microphone"),
            Self::Webcam => en("Webcam"),
            Self::Printer => en("Printer forwarding"),
            Self::Usb => en("Approved USB devices"),
            Self::Tablet => en("Drawing tablet"),
            Self::SecurityKey => en("Security keys"),
        }
    }

    pub const fn is_recording_class(self) -> bool {
        matches!(self, Self::Microphone | Self::Webcam)
    }
}

/// Live host grants for this device. Defaults to deny-all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkGrants {
    pub view: bool,
    pub control: bool,
    pub wan: bool,
    /// Separate grant for the workstation-scoped integrated terminal.
    pub terminal: bool,
    pub clipboard_read: bool,
    pub clipboard_write: bool,
    pub files_read: bool,
    pub files_write: bool,
    pub mounts: bool,
    pub notifications: bool,
    /// Host requires the PC owner to approve the next attachment locally.
    pub approval_required: bool,
    /// Client requires a local biometric or PIN check before attaching.
    pub local_auth_required: bool,
    /// Explicitly granted peripheral classes.
    pub peripherals: BTreeSet<PeripheralClass>,
}

impl WorkGrants {
    pub fn can_control(&self) -> bool {
        self.control
    }

    pub fn can_watch(&self) -> bool {
        self.view || self.control
    }

    pub fn can_open_terminal(&self) -> bool {
        self.control && self.terminal
    }

    pub fn has_peripheral(&self, class: PeripheralClass) -> bool {
        self.control && self.peripherals.contains(&class)
    }

    pub fn can_clipboard_read(&self) -> bool {
        self.control && self.clipboard_read
    }

    pub fn can_clipboard_write(&self) -> bool {
        self.control && self.clipboard_write
    }

    pub fn can_files_read(&self) -> bool {
        self.control && self.files_read
    }

    pub fn can_files_write(&self) -> bool {
        self.control && self.files_write
    }

    pub fn can_mount(&self) -> bool {
        self.control && self.mounts
    }
}

/// One attached controller or viewer summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkMember {
    /// Opaque host visit id used for targeted viewer removal.
    pub visit_id: u64,
    pub device: String,
    pub role: WorkRole,
    pub is_self: bool,
    pub since_label: String,
}

/// One line in the host readiness summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadinessItem {
    pub label: String,
    pub ready: bool,
    pub detail: Option<String>,
}

/// PC readiness summary projected from host Work checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkReadiness {
    pub ready: bool,
    pub summary: String,
    pub windows_edition: String,
    pub session_provider: String,
    pub encoder: String,
    pub isolation_verified: bool,
    /// Authoritative virtual display count reported by host `GET /workstation/status`.
    pub display_count: u32,
    /// True only when the live controller `Service::WebAuthn` channel is actively bound (M2).
    pub webauthn_channel_bound: bool,
    pub checks: Vec<ReadinessItem>,
    pub next_step: Option<String>,
}

/// Compact summary of a recently used workspace shown on Overview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentWorkspaceSummary {
    pub key: String,
    pub name: String,
    pub template: Template,
    pub apps: u32,
    pub displays: u32,
}

/// Lifecycle state of an approved workstation application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AppLaunchState {
    #[default]
    Closed,
    Preparing,
    Running,
    Uncertain,
}

/// How an application handles launching when it may already be running on the PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AppHandoffPolicy {
    /// Opens a separate instance inside the workstation by default.
    #[default]
    SeparateInstanceOnly,
    /// Offers explicit document/session transfer with confirmation before affecting the PC original.
    DocumentHandoff {
        open_on_pc: bool,
        document_hint: Option<String>,
        affects_original: String,
    },
    /// Single-instance app whose activation would disturb the physical PC; refused before launch.
    RefusedSingleInstance { reason: String },
}

/// One approved application entry in the Applications sub-view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkAppEntry {
    pub app_id: u64,
    pub name: String,
    pub category: String,
    pub pinned: bool,
    pub state: AppLaunchState,
    pub presentation: Option<u64>,
    pub handoff: AppHandoffPolicy,
    pub can_create_shortcut: bool,
}

/// Kind of process in the workstation-scoped Task Manager.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkProcessKind {
    #[default]
    App,
    Worker,
}

/// One workstation-scoped process entry verified by PID and creation time.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkProcessEntry {
    pub pid: u32,
    pub created_unix_ms: u64,
    pub label: String,
    pub kind: WorkProcessKind,
    /// `None` when the host does not report per-process CPU telemetry (rendered as `—`).
    pub cpu_pct: Option<f32>,
    /// `None` when the host does not report per-process memory telemetry (rendered as `—`).
    pub memory_mib: Option<u32>,
    pub can_terminate: bool,
}

/// State of the workstation-scoped integrated terminal (strictly gated by `grants.terminal`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkTerminalState {
    pub running: bool,
    pub app_id: Option<u64>,
    pub note: Option<String>,
}

/// Orientation of a virtual workstation monitor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DisplayOrientation {
    #[default]
    Landscape,
    Portrait,
    LandscapeFlipped,
    PortraitFlipped,
}

impl DisplayOrientation {
    pub const ALL: [Self; 4] = [
        Self::Landscape,
        Self::Portrait,
        Self::LandscapeFlipped,
        Self::PortraitFlipped,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Landscape => en("Landscape"),
            Self::Portrait => en("Portrait"),
            Self::LandscapeFlipped => en("Landscape (flipped)"),
            Self::PortraitFlipped => en("Portrait (flipped)"),
        }
    }

    pub const fn is_portrait(self) -> bool {
        matches!(self, Self::Portrait | Self::PortraitFlipped)
    }

    pub const fn matches_dimensions(self, width: u32, height: u32) -> bool {
        if self.is_portrait() {
            height >= width
        } else {
            width >= height
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Landscape => Self::Portrait,
            Self::Portrait => Self::LandscapeFlipped,
            Self::LandscapeFlipped => Self::PortraitFlipped,
            Self::PortraitFlipped => Self::Landscape,
        }
    }
}

/// One virtual display in the workstation layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkDisplayEntry {
    pub id: u64,
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_pct: u16,
    pub orientation: DisplayOrientation,
    pub primary: bool,
    pub refresh_hz: u32,
}

impl WorkDisplayEntry {
    /// Minimum virtual display width/height enforced by host `services/displays.rs`.
    pub const MIN_DIM: u32 = 200;
    /// Maximum virtual display width/height enforced by host `services/displays.rs`.
    pub const MAX_DIM: u32 = 8192;
    /// Minimum virtual display scale percentage (`100%`).
    pub const MIN_SCALE_PCT: u16 = 100;
    /// Maximum virtual display scale percentage (`500%`).
    pub const MAX_SCALE_PCT: u16 = 500;

    /// Clamps `width` into `200..=8192` and rounds down to an even number matching host validation.
    pub const fn clamp_even_width(width: u32) -> u32 {
        let clamped = if width < Self::MIN_DIM {
            Self::MIN_DIM
        } else if width > Self::MAX_DIM {
            Self::MAX_DIM
        } else {
            width
        };
        clamped & !1
    }

    /// Clamps `height` into `200..=8192`.
    pub const fn clamp_height(height: u32) -> u32 {
        if height < Self::MIN_DIM {
            Self::MIN_DIM
        } else if height > Self::MAX_DIM {
            Self::MAX_DIM
        } else {
            height
        }
    }

    /// Switches orientation and auto-swaps `(width, height)` cleanly when crossing between
    /// landscape (`0/180°`) and portrait (`90/270°`) so dimensions always satisfy host checks.
    pub fn set_orientation_preserving_aspect(&mut self, next: DisplayOrientation) {
        if self.orientation.is_portrait() != next.is_portrait() {
            std::mem::swap(&mut self.width, &mut self.height);
        }
        self.orientation = next;
        self.ensure_valid_dimensions();
    }

    /// Applies a canonical `(long_side, short_side)` preset respecting the current orientation.
    pub fn apply_resolution_preset(&mut self, long_side: u32, short_side: u32) {
        let (big, small) = if long_side >= short_side {
            (long_side, short_side)
        } else {
            (short_side, long_side)
        };
        if self.orientation.is_portrait() {
            self.width = Self::clamp_even_width(small);
            self.height = Self::clamp_height(big);
        } else {
            self.width = Self::clamp_even_width(big);
            self.height = Self::clamp_height(small);
        }
        self.ensure_valid_dimensions();
    }

    /// Enforces host `200..=8192`, even width, `100..=500%` scale, and orientation-matching dimensions.
    pub fn ensure_valid_dimensions(&mut self) {
        self.width = Self::clamp_even_width(self.width);
        self.height = Self::clamp_height(self.height);
        if !self.orientation.matches_dimensions(self.width, self.height) {
            std::mem::swap(&mut self.width, &mut self.height);
            self.width = Self::clamp_even_width(self.width);
            self.height = Self::clamp_height(self.height);
        }
        self.scale_pct = self
            .scale_pct
            .clamp(Self::MIN_SCALE_PCT, Self::MAX_SCALE_PCT);
    }

    /// Enforces Decision 1A single-panel invariants: primary panel at origin `(0, 0)` with valid
    /// dimensions, orientation-matching aspect, and `100..=500%` scale.
    pub fn normalize_single_panel(&mut self) {
        self.x = 0;
        self.y = 0;
        self.primary = true;
        self.ensure_valid_dimensions();
    }
}

/// One saved display layout preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDisplayLayout {
    pub id: String,
    pub name: String,
    pub display_count: usize,
    pub active: bool,
}

/// One peripheral device available for workstation-only forwarding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkPeripheralDevice {
    pub id: u64,
    pub class: PeripheralClass,
    pub name: String,
    pub attached: bool,
    pub active_recording: bool,
    pub remembered: bool,
}

/// Live toggles and privacy verification status on the Devices sub-view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkDeviceSettings {
    pub clipboard_read_enabled: bool,
    pub clipboard_write_enabled: bool,
    pub notifications_enabled: bool,
    pub remember_identities_opt_in: bool,
    pub privacy_verified: bool,
    pub mic_muted: bool,
}

/// Host-advertised additive workstation capabilities projected into UI controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkUiCapabilities {
    pub security_key: bool,
    pub wheel_input: bool,
    pub pen_input: bool,
    pub clipboard_image: bool,
    pub files_download: bool,
    pub multi_app: bool,
    pub microphone: bool,
    pub desktop_presentation: bool,
    /// An unused browser code lapses after an hour, so longer visits are offered.
    pub browser_code_expiry: bool,
    /// True only when the host supports multi-panel virtual display layouts (Decision 1A is single-panel).
    pub multi_display: bool,
    /// True only when the host exposes authenticated quality-mode mutation endpoints.
    pub host_quality_controls: bool,
    /// True only when the host exposes authenticated resource-profile / custom-cap endpoints.
    pub host_resource_controls: bool,
    /// True only when the host exposes authenticated saved-layout switching.
    pub saved_layouts: bool,
    /// True only when the host exposes authenticated drive-mount toggling.
    pub drive_mounts: bool,
    /// True only when the host/client shortcut workflow is wired end to end.
    pub app_shortcuts: bool,
}

/// One shared folder exposed to this device (opaque `share_id`, never an OS path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkSharedFolder {
    pub id: String,
    pub share_id: u64,
    pub name: String,
    pub read_only: bool,
    pub mounted: bool,
}

/// One clickable breadcrumb segment in the shared-folder browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkBrowseBreadcrumb {
    pub entry_id: Option<u64>,
    pub label: String,
}

/// One file or directory entry returned by `POST /workstation/files` (`ListDirectory`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkBrowseEntry {
    pub entry_id: u64,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub version: u64,
    pub modified_label: String,
    pub has_sha256: bool,
}

/// Live bounded directory browsing state inside the Work Files sub-view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkFileBrowserState {
    pub active_share_id: Option<u64>,
    pub active_share_name: String,
    pub active_share_read_only: bool,
    pub breadcrumbs: Vec<WorkBrowseBreadcrumb>,
    pub entries: Vec<WorkBrowseEntry>,
    pub next_cursor: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub policy_revision: u64,
}

impl WorkFileBrowserState {
    pub fn current_parent_entry(&self) -> Option<u64> {
        self.breadcrumbs.last().and_then(|crumb| crumb.entry_id)
    }
}

/// One selected drive mount exposed to the workstation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkDriveMount {
    pub id: String,
    pub label: String,
    pub mounted: bool,
    pub read_only: bool,
}

/// Lifecycle state of an inbound file clipboard offer (H8): stays actionable until the host
/// confirms negotiation, and exposes Retry + Decline with error detail if rejected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WorkFileOfferState {
    #[default]
    Pending,
    Negotiating,
    Accepted,
    Failed(String),
}

/// One pending file clipboard offer requiring explicit acceptance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkFileOffer {
    pub offer_id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub source_label: String,
    pub accepted: bool,
    pub state: WorkFileOfferState,
}

/// Direction of a resumable file transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransferDirection {
    Upload,
    Download,
}

/// Verification and progress state of a workstation file transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransferStatus {
    AwaitingConsent,
    InProgress,
    PausedResumable,
    VerifyingIntegrity,
    CompletedVerified,
    FailedIntegrity,
    FailedPublication,
    Cancelled,
}

/// Whether a transfer was started directly in shared folders or through the clipboard file path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransferOrigin {
    Direct,
    Clipboard,
}

/// One active, resumable, or completed workstation file transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkFileTransfer {
    pub transfer_id: u64,
    pub name: String,
    pub direction: TransferDirection,
    pub origin: TransferOrigin,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub status: TransferStatus,
    pub integrity_verified: bool,
    pub requires_fresh_consent: bool,
    pub detail: Option<String>,
}

/// Adaptive workstation image quality profile (§5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkQualityMode {
    #[default]
    TextFullChroma,
    Drawing3dLowLatency,
    VideoCadence,
    CreativeColor,
    LosslessDesktop,
}

impl WorkQualityMode {
    pub const ALL: [Self; 5] = [
        Self::TextFullChroma,
        Self::Drawing3dLowLatency,
        Self::VideoCadence,
        Self::CreativeColor,
        Self::LosslessDesktop,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::TextFullChroma => "work-quality-text",
            Self::Drawing3dLowLatency => "work-quality-drawing",
            Self::VideoCadence => "work-quality-video",
            Self::CreativeColor => "work-quality-creative",
            Self::LosslessDesktop => "work-quality-lossless",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TextFullChroma => en("Text & fine lines (4:4:4)"),
            Self::Drawing3dLowLatency => en("Drawing & 3D (low latency)"),
            Self::VideoCadence => en("Video cadence"),
            Self::CreativeColor => en("Creative color"),
            Self::LosslessDesktop => en("Lossless desktop"),
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::TextFullChroma => {
                en("Native resolution, full chroma and idle frame suppression for crisp text.")
            }
            Self::Drawing3dLowLatency => {
                en("Prioritizes input delay and refresh responsiveness for pen and 3D work.")
            }
            Self::VideoCadence => en("Smooth frame pacing for timeline playback and calls."),
            Self::CreativeColor => {
                en("Verified transfer function, primaries, range and bit depth for color work.")
            }
            Self::LosslessDesktop => {
                en("Exact decoded sample equality for colored text and fine edges.")
            }
        }
    }
}

/// Compatibility report shown before selecting Lossless desktop mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LosslessCompatibility {
    #[default]
    Compatible,
    Incompatible {
        reason: String,
    },
}

/// Host resource allocation profile (§5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkResourceProfile {
    #[default]
    Balanced,
    ProtectLocalGaming,
    WorkstationPriority,
    Custom,
}

impl WorkResourceProfile {
    pub const ALL: [Self; 4] = [
        Self::Balanced,
        Self::ProtectLocalGaming,
        Self::WorkstationPriority,
        Self::Custom,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Balanced => "work-resource-balanced",
            Self::ProtectLocalGaming => "work-resource-gaming",
            Self::WorkstationPriority => "work-resource-priority",
            Self::Custom => "work-resource-custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Balanced => en("Balanced"),
            Self::ProtectLocalGaming => en("Protect local gaming"),
            Self::WorkstationPriority => en("Prioritize second desktop"),
            Self::Custom => en("Custom"),
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Balanced => {
                en("Automatically protects local gaming under GPU or encoder contention.")
            }
            Self::ProtectLocalGaming => {
                en("Limits how much processing power the second desktop uses so your game stays smooth.")
            }
            Self::WorkstationPriority => {
                en("Gives the second desktop priority for faster responses and smoother video.")
            }
            Self::Custom => en("Set your own limits for the second desktop on the PC."),
        }
    }
}

/// Custom provider-enforced resource limits for [`WorkResourceProfile::Custom`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustomResourceCaps {
    pub cpu_cap_pct: u8,
    pub bandwidth_mbps: u16,
    pub max_fps: u16,
    /// Only offered and applied when `can_enforce_gpu_cap` is true.
    pub gpu_cap_pct: Option<u8>,
    pub can_enforce_gpu_cap: bool,
}

impl Default for CustomResourceCaps {
    fn default() -> Self {
        Self {
            cpu_cap_pct: 60,
            bandwidth_mbps: 45,
            max_fps: 60,
            gpu_cap_pct: None,
            can_enforce_gpu_cap: false,
        }
    }
}

/// Live workstation-scoped telemetry (never reports system-wide unrelated processes).
/// Optional fields render as `—` when not reported by the host instead of fabricated zeroes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkTelemetry {
    pub scope_label: String,
    pub cpu_pct: Option<f32>,
    pub gpu_pct: Option<f32>,
    pub vram_used_mib: Option<u32>,
    pub vram_total_mib: Option<u32>,
    pub ram_used_mib: Option<u32>,
    pub ram_total_mib: Option<u32>,
    pub bandwidth_kbps: u32,
    pub video_fps: f32,
    pub encode_ms: Option<f32>,
    pub sample_age_ms: u64,
    pub contention_throttled: bool,
}

/// Connection diagnostics and actionable safe recovery steps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectionDiagnostic {
    pub path_label: String,
    pub healthy: bool,
    pub summary: String,
    pub recovery_steps: Vec<String>,
}

/// Browser intents carry no secrets. The coordinator resolves the code on the issuing visit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserAction {
    /// A new code for a visit of this length.
    Issue {
        seconds: u32,
    },
    Copy,
    Revoke,
}

/// Only a verified list response can opt into manual entry for an older host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ViewerChoices {
    #[default]
    Unloaded,
    Manual,
    Devices(Vec<rubylight_native_api::workstation::ViewerInvitee>),
}

/// Full live Work host projection stored in `Host.native.work`.
///
/// When `Host.native.work` is `None`, the Work destination keeps the truthful
/// placeholder and never claims a host without verified Work control can start a session.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkHostState {
    pub generation: u64,
    pub revision: u64,
    pub phase: WorkSessionPhase,
    pub readiness: WorkReadiness,
    pub grants: WorkGrants,
    pub controller: Option<WorkMember>,
    pub viewers: Vec<WorkMember>,
    /// Authoritative role from this client's live attachment ticket; never inferred from device names.
    pub local_role: WorkRole,
    pub viewer_choices: ViewerChoices,
    pub presentation: PresentationMode,
    pub active_display_id: Option<u64>,
    pub recent_workspaces: Vec<RecentWorkspaceSummary>,
    pub apps: Vec<WorkAppEntry>,
    pub processes: Vec<WorkProcessEntry>,
    pub terminal: WorkTerminalState,
    pub displays: Vec<WorkDisplayEntry>,
    pub saved_layouts: Vec<SavedDisplayLayout>,
    pub peripherals: Vec<WorkPeripheralDevice>,
    pub device_settings: WorkDeviceSettings,
    pub capabilities: WorkUiCapabilities,
    pub shared_folders: Vec<WorkSharedFolder>,
    pub file_browser: WorkFileBrowserState,
    pub drive_mounts: Vec<WorkDriveMount>,
    pub file_offers: Vec<WorkFileOffer>,
    pub transfers: Vec<WorkFileTransfer>,
    pub quality_mode: WorkQualityMode,
    pub lossless_compat: LosslessCompatibility,
    pub battery_saver: bool,
    pub resource_profile: WorkResourceProfile,
    /// PC-reported profile and targets in frames per second and kbit/s.
    pub video_limits: Option<(WorkResourceProfile, u32, u32)>,
    pub custom_caps: CustomResourceCaps,
    pub telemetry: Option<WorkTelemetry>,
    pub diagnostics: ConnectionDiagnostic,
    pub status_notice: Option<String>,
    pub input_release_shortcut: String,
    pub recording_active: bool,
    pub sharing_active: bool,
}

impl Default for WorkHostState {
    fn default() -> Self {
        Self {
            generation: 0,
            revision: 0,
            phase: WorkSessionPhase::Idle,
            readiness: WorkReadiness::default(),
            grants: WorkGrants::default(),
            controller: None,
            viewers: Vec::new(),
            local_role: WorkRole::None,
            viewer_choices: ViewerChoices::default(),
            presentation: PresentationMode::Desktop,
            active_display_id: None,
            recent_workspaces: Vec::new(),
            apps: Vec::new(),
            processes: Vec::new(),
            terminal: WorkTerminalState::default(),
            displays: Vec::new(),
            saved_layouts: Vec::new(),
            peripherals: Vec::new(),
            device_settings: WorkDeviceSettings::default(),
            capabilities: WorkUiCapabilities::default(),
            shared_folders: Vec::new(),
            file_browser: WorkFileBrowserState::default(),
            drive_mounts: Vec::new(),
            file_offers: Vec::new(),
            transfers: Vec::new(),
            quality_mode: WorkQualityMode::TextFullChroma,
            lossless_compat: LosslessCompatibility::Compatible,
            battery_saver: false,
            resource_profile: WorkResourceProfile::Balanced,
            video_limits: None,
            custom_caps: CustomResourceCaps::default(),
            telemetry: None,
            diagnostics: ConnectionDiagnostic::default(),
            status_notice: None,
            input_release_shortcut: "Ctrl+Alt+Shift+R".to_owned(),
            recording_active: false,
            sharing_active: false,
        }
    }
}

impl WorkHostState {
    /// Whether this device currently holds controller ownership.
    pub fn self_is_controller(&self) -> bool {
        self.controller
            .as_ref()
            .is_some_and(|member| member.is_self)
    }

    /// Whether this device currently participates as a viewer according to its live ticket role.
    /// Viewer rows never infer self identity from display names.
    pub fn self_is_viewer(&self) -> bool {
        self.local_role == WorkRole::Viewer
    }

    /// Describe only the grants this PC reported. A viewer ticket cannot exercise control
    /// even if the device has permission to request it. Approval is separate from access.
    pub(crate) fn access_label(&self) -> &'static str {
        let grants = &self.grants;
        if !grants.can_watch() {
            return en("No access");
        }
        if self.self_is_viewer() || !grants.can_control() {
            return en("View");
        }
        if grants.wan || grants.mounts || !grants.view {
            return en("Custom");
        }
        let extra = [
            grants.terminal,
            grants.clipboard_read,
            grants.clipboard_write,
            grants.files_read,
            grants.files_write,
            grants.notifications,
        ];
        if grants.peripherals.is_empty() && !extra.contains(&true) {
            en("Control")
        } else if !extra.contains(&false)
            && PeripheralClass::ALL
                .into_iter()
                .all(|class| grants.has_peripheral(class))
        {
            en("Full access")
        } else {
            en("Custom")
        }
    }

    /// Names of currently running apps affected by a workstation restart or sign-out.
    pub fn running_app_names(&self) -> Vec<String> {
        self.apps
            .iter()
            .filter(|app| {
                matches!(
                    app.state,
                    AppLaunchState::Running | AppLaunchState::Preparing
                )
            })
            .map(|app| app.name.clone())
            .collect()
    }

    /// Whether any recording peripheral (unmuted microphone or webcam) is currently active.
    pub fn any_recording_active(&self) -> bool {
        let mic_muted = self.device_settings.mic_muted;
        let attached_recording = self.peripherals.iter().any(|dev| {
            dev.attached
                && match dev.class {
                    PeripheralClass::Microphone => !mic_muted,
                    PeripheralClass::Webcam => true,
                    _ => dev.active_recording,
                }
        });
        attached_recording || (self.recording_active && !mic_muted)
    }

    /// True while an isolated microphone peripheral is attached.
    pub fn microphone_attached(&self) -> bool {
        self.peripherals
            .iter()
            .any(|dev| dev.class == PeripheralClass::Microphone && dev.attached)
    }

    /// True while an isolated playback peripheral is attached.
    pub fn playback_attached(&self) -> bool {
        self.peripherals
            .iter()
            .any(|dev| dev.class == PeripheralClass::Playback && dev.attached)
    }

    /// Count of active or resumable file transfers.
    pub fn active_transfer_count(&self) -> usize {
        self.transfers
            .iter()
            .filter(|t| {
                matches!(
                    t.status,
                    TransferStatus::InProgress
                        | TransferStatus::PausedResumable
                        | TransferStatus::AwaitingConsent
                        | TransferStatus::VerifyingIntegrity
                )
            })
            .count()
    }
}

/// Typed user action emitted by every Work sub-view, toolbar control, and confirmation dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkIntent {
    // Session lifecycle
    Start,
    Resume,
    Watch,
    CancelStart,
    Handoff,
    Disconnect,
    RestartConfirmed {
        expected_generation: u64,
        expected_revision: u64,
    },
    EndConfirmed {
        expected_generation: u64,
        expected_revision: u64,
    },
    RefreshStatus,

    // Viewers & presentation
    Browser(BrowserAction),
    RefreshViewers,
    InviteViewer {
        device: String,
    },
    RemoveViewer {
        visit_id: u64,
    },
    SwitchPresentation(PresentationMode),
    /// Confirmed switch to Full Desktop or Single Monitor bound to exact generation,
    /// revision, target presentation, confirmed viewer visit IDs, and viewer sharing
    /// decision (`reauthorize_viewers: false` disconnects viewers atomically; `true`
    /// explicitly reauthorizes the listed nonzero `viewer_visit_ids`) (B5).
    ConfirmDesktopSwitch {
        target: PresentationMode,
        expected_generation: u64,
        expected_revision: u64,
        viewer_visit_ids: Vec<u64>,
        reauthorize_viewers: bool,
    },
    ReleaseInput,

    // Workspaces
    RestoreWorkspace {
        key: String,
    },

    // Applications, handoff, task manager & terminal
    LaunchApp {
        app_id: u64,
    },
    TogglePinApp {
        app_id: u64,
        pinned: bool,
    },
    CreateAppShortcut {
        app_id: u64,
    },
    TransferApp {
        app_id: u64,
        close_original_after_verify: bool,
    },
    CloseAppWindow {
        app_id: u64,
    },
    TerminateProcess {
        pid: u32,
        created_unix_ms: u64,
    },
    OpenTerminal,

    // Displays
    MatchClientMonitors,
    ApplyDisplays {
        expected_revision: u64,
        displays: Vec<WorkDisplayEntry>,
    },
    ApplySavedLayout {
        layout_id: String,
    },
    SelectActiveDisplay {
        display_id: u64,
    },

    // Devices & peripherals (grant-gated before emission)
    TogglePeripheral {
        peripheral_id: u64,
        class: PeripheralClass,
        attach: bool,
    },
    SetPeripheralRemembered {
        peripheral_id: u64,
        remembered: bool,
    },
    SetClipboardRead(bool),
    SetClipboardWrite(bool),
    SetNotifications(bool),
    SetRememberIdentitiesOptIn(bool),
    ToggleMicrophoneMute,

    // Files & transfers
    RefreshSharedFolders,
    BrowseSharedFolder {
        folder_id: String,
    },
    BrowseDirectory {
        share_id: u64,
        parent_entry: Option<u64>,
        cursor: Option<String>,
    },
    DownloadSharedFile {
        share_id: u64,
        entry_id: u64,
        name: String,
    },
    UploadFilesToShare {
        share_id: u64,
        parent_entry: Option<u64>,
    },
    /// Opens an explicit local file picker to offer one selected file to the workstation
    /// clipboard (`RWBN` kind `7` upload) without reading files silently or auto-exporting the OS
    /// clipboard. Requires both Clipboard write and Files write grants on this PC.
    UploadClipboardFile,
    ToggleDriveMount {
        mount_id: String,
        mount: bool,
    },
    AcceptFileOffer {
        offer_id: u64,
    },
    DeclineFileOffer {
        offer_id: u64,
    },
    PauseTransfer {
        transfer_id: u64,
    },
    ResumeTransfer {
        transfer_id: u64,
    },
    CancelTransfer {
        transfer_id: u64,
    },

    // Navigation quick access from stream toolbar
    OpenWorkTab(WorkTab),

    // Performance & diagnostics
    SetQualityMode(WorkQualityMode),
    SetBatterySaver(bool),
    SetResourceProfile(WorkResourceProfile),
    ApplyCustomResourceCaps(CustomResourceCaps),
    RunConnectionDiagnostics,
}

/// Immutable attachment identity tag propagated from `WorkCoordinator` into `WorkUiState`
/// so launcher confirmation dialogs (`WorkDialog`) and emitted confirmation intents
/// (`HostWorkIntent`) bind strictly to the exact attachment instance present when the
/// dialog opened — never `host_id` alone (B2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkAttachmentTag {
    pub host_id: u64,
    pub attachment_epoch: u64,
    pub generation: u64,
}

impl WorkIntent {
    /// True for destructive or audience-sharing confirmation intents emitted from a
    /// [`super::dialogs::WorkDialog`] modal, which MUST bind strictly to the immutable
    /// [`WorkAttachmentTag`] captured when the dialog opened (B2).
    pub fn is_confirmation(&self) -> bool {
        matches!(
            self,
            Self::RestartConfirmed { .. }
                | Self::Browser(_)
                | Self::EndConfirmed { .. }
                | Self::ConfirmDesktopSwitch { .. }
                | Self::TransferApp { .. }
        )
    }
}

/// A [`WorkIntent`] tagged with the PC it targets and optional immutable attachment binding,
/// returned by `Launcher::take_work_intents`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostWorkIntent {
    pub host: u64,
    /// Exact attachment binding captured when the originating control or modal dialog opened (B2).
    pub attachment: Option<WorkAttachmentTag>,
    pub intent: WorkIntent,
}
