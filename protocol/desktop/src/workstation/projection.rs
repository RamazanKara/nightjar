//! Pure projection from host-verified `/api/native/v1/workstation/*` wire
//! snapshots into `nightjar_desktop_ui::ui::work::WorkHostState`.
//!
//! Strict gating rule: `Host.native.work` is populated ONLY when the host
//! advertises `Feature::WorkstationControl` AND `GET /workstation/status`
//! succeeds. When absent, refused, or offline, `None` is returned so the Work
//! destination keeps its truthful placeholder.

use std::collections::{BTreeMap, BTreeSet};

use nightjar_core::http::native_api::{
    workspace::{Display as WorkspaceDisplay, Orientation as WorkspaceOrientation},
    workstation::{
        AppState, Apps, CallerStatus, Disconnected, Displays, FilesReply, Manage, MemberSummary,
        PeripheralClass as WirePeripheral, ProcessKind, RefusalReason, Status,
        Telemetry as WireTelemetry, VideoProfile, Viewers, WorkDisplay, WorkOrientation, WorkPhase,
        WorkRole as WireRole, WorkstationCapabilities,
    },
};
use nightjar_desktop_config::strings::{en, tr};
use nightjar_desktop_media::workstation::WORK_RELEASE_INPUT_SHORTCUT;
use nightjar_desktop_ui::ui::work::{
    AppHandoffPolicy, AppLaunchState, ConnectionDiagnostic, DisplayOrientation, PeripheralClass,
    PresentationMode, WorkAppEntry, WorkBrowseBreadcrumb, WorkBrowseEntry, WorkDeviceSettings,
    WorkDisplayEntry, WorkFileBrowserState, WorkGrants, WorkHostState, WorkMember,
    WorkPeripheralDevice, WorkProcessEntry, WorkProcessKind, WorkReadiness, WorkResourceProfile,
    WorkRole, WorkSessionPhase, WorkSharedFolder, WorkTelemetry, WorkTerminalState,
    WorkUiCapabilities,
};

use super::files::format_unix_ms_label;

/// Optional supplementary host snapshots cached alongside `GET /workstation/status`.
#[derive(Clone, Debug, Default)]
pub struct WorkExtras {
    pub displays: Option<Displays>,
    pub apps: Option<Apps>,
    pub viewers: Option<Viewers>,
    pub manage: Option<Manage>,
    pub capabilities: WorkstationCapabilities,
    pub path_label: Option<String>,
    pub status_notice: Option<String>,
    pub local_role: Option<WorkRole>,
    /// Authoritative attachment ticket scope (`"desktop"`, `"apps"`, `"app-*"`, etc.) (B5).
    pub ticket_scope: Option<String>,
}

/// Maps an authoritative host `AttachmentTicket.scope` string to its initial [`PresentationMode`] (B5).
/// Never defaults `"apps"` / `"app-*"` tickets to Full Desktop.
pub fn presentation_mode_from_scope(scope: &str) -> PresentationMode {
    let trimmed = scope.trim();
    if trimmed.eq_ignore_ascii_case("apps")
        || trimmed
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("app-"))
        || trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("apps-"))
    {
        PresentationMode::AppWindows
    } else {
        PresentationMode::Desktop
    }
}

/// True only when the host has verified isolated child-session WebAuthn support
/// AND this controller holds an explicit live `security_key` peripheral grant.
#[cfg(test)]
pub fn security_key_channel_ready(status: &Status) -> bool {
    status.caller.has_security_key() && status.capabilities.security_key
}

/// Strict gate: projects `WorkHostState` ONLY when the host advertises
/// `Feature::WorkstationControl` AND `status` succeeded. Returns `None` otherwise
/// so `Host.native.work` preserves the truthful placeholder.
pub fn project_if_offered(
    offers_workstation_control: bool,
    status: Option<&Status>,
    previous: Option<&WorkHostState>,
    extras: &WorkExtras,
    _local_device_name: &str,
) -> Option<WorkHostState> {
    if !offers_workstation_control {
        return None;
    }
    let status = status?;
    Some(project_work_host_state(previous, status, extras))
}

/// Outcome of applying a `FilesOperation::ListDirectory` reply to the UI
/// file browser projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectoryReplyOutcome {
    /// Reply matched the active policy revision and was applied cleanly.
    Applied,
    /// Host `policy_revision` advanced; caller must refresh shares / re-list
    /// cleanly instead of continuing pagination on a stale revision.
    PolicyRevisionChanged,
    /// Paginated reply did not match the currently open share or directory and was discarded (H7).
    StaleTarget,
}

/// Projects a live [`Status`] (plus optional displays/apps/viewers/manage snapshots)
/// into [`WorkHostState`], preserving local non-authoritative preferences clamped to
/// the host's live grants.
pub fn project_work_host_state(
    previous: Option<&WorkHostState>,
    status: &Status,
    extras: &WorkExtras,
) -> WorkHostState {
    let phase = map_phase(status.phase, status.generation);
    let grants = map_grants(&status.caller, previous.map(|p| &p.grants));
    let capabilities = map_capabilities(status.capabilities);
    let running = matches!(phase, WorkSessionPhase::Active | WorkSessionPhase::Detached);
    // Only a live Active/Detached attachment has an authoritative local participant role.
    let local_role = if running { extras.local_role } else { None };

    // Never carry session-scoped state (transfers, offers, file browser,
    // shares, apps, displays) across generation changes or into Ended/Idle.
    let same_generation = previous.filter(|p| {
        p.generation == status.generation
            && status.generation != 0
            && !matches!(phase, WorkSessionPhase::Ended | WorkSessionPhase::Idle)
    });
    let same_session = same_generation
        .filter(|_| matches!(phase, WorkSessionPhase::Active | WorkSessionPhase::Detached));

    let controller = status.controller.as_ref().map(|member| {
        // Device names are display labels. Two paired clients can share one.
        let is_self = local_role == Some(WorkRole::Control);
        WorkMember {
            visit_id: 0,
            device: member_label(&member.device, member.away),
            role: map_role(member.role),
            is_self,
            since_label: format_since(member.since_unix_ms),
        }
    });

    let viewers = project_viewers(status, extras.viewers.as_ref());
    let displays = project_displays(
        extras
            .displays
            .as_ref()
            .filter(|d| running && d.generation == status.generation),
        same_session,
        capabilities.multi_display,
    );
    let apps = project_apps(
        extras
            .apps
            .as_ref()
            .filter(|a| running && a.generation == status.generation),
        same_session,
        capabilities.app_shortcuts,
    );
    let (processes, peripherals, terminal) = project_manage(
        extras
            .manage
            .as_ref()
            .filter(|m| running && m.generation == status.generation),
        &grants,
        same_session,
    );

    let active_display_id = same_generation
        .and_then(|p| p.active_display_id)
        .filter(|id| displays.iter().any(|d| d.id == *id))
        .or_else(|| displays.iter().find(|d| d.primary).map(|d| d.id))
        .or_else(|| displays.first().map(|d| d.id));

    let presentation = if let Some(scope) = extras.ticket_scope.as_deref() {
        match presentation_mode_from_scope(scope) {
            PresentationMode::AppWindows => PresentationMode::AppWindows,
            PresentationMode::Desktop => match same_generation.map(|p| p.presentation) {
                Some(PresentationMode::SingleMonitor { display_id })
                    if displays.is_empty() || displays.iter().any(|d| d.id == display_id) =>
                {
                    PresentationMode::SingleMonitor { display_id }
                }
                _ => PresentationMode::Desktop,
            },
            PresentationMode::SingleMonitor { display_id } => {
                PresentationMode::SingleMonitor { display_id }
            }
        }
    } else {
        same_generation
            .map(|p| match p.presentation {
                PresentationMode::SingleMonitor { display_id }
                    if !displays.is_empty() && !displays.iter().any(|d| d.id == display_id) =>
                {
                    PresentationMode::Desktop
                }
                mode => mode,
            })
            .unwrap_or(PresentationMode::Desktop)
    };

    let privacy_verified = status.ready && phase != WorkSessionPhase::Blocked;
    let device_settings = project_device_settings(
        &grants,
        privacy_verified,
        previous.map(|p| &p.device_settings),
    );
    let telemetry = status.telemetry.map(map_telemetry);
    let mut readiness = project_readiness(status, phase);
    readiness.webauthn_channel_bound =
        same_session.is_some_and(|p| p.readiness.webauthn_channel_bound);
    let diagnostics = project_diagnostics(status, phase, extras.path_label.as_deref(), previous);

    let locked = status.disconnected == Some(Disconnected::PcLocked);
    let ending = en("The second desktop is ending on the PC.");
    let status_notice = extras
        .status_notice
        .clone()
        .or_else(|| status.ending.then(|| ending.to_owned()))
        .or_else(|| locked.then(|| en("The PC was locked.").to_owned()))
        .or_else(|| {
            previous
                .filter(|prev| {
                    prev.revision == status.revision && prev.generation == status.generation
                })
                .and_then(|prev| prev.status_notice.clone())
                // Over once the PC no longer says so.
                .filter(|notice| notice != ending)
        });

    let recording_active = peripherals.iter().any(|p| {
        p.attached
            && match p.class {
                PeripheralClass::Microphone => !device_settings.mic_muted,
                PeripheralClass::Webcam => true,
                _ => false,
            }
    });
    let sharing_active = !viewers.is_empty();
    let can_files = grants.can_files_read() || grants.can_files_write();
    let shared_folders = if can_files {
        same_session
            .map(|p| p.shared_folders.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let file_browser = if grants.can_files_read() {
        same_session
            .map(|p| p.file_browser.clone())
            .unwrap_or_default()
    } else {
        WorkFileBrowserState::default()
    };
    let drive_mounts = if capabilities.drive_mounts {
        same_session
            .map(|p| p.drive_mounts.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let file_offers = same_session
        .map(|p| p.file_offers.clone())
        .unwrap_or_default();
    let transfers = same_session
        .map(|p| p.transfers.clone())
        .unwrap_or_default();

    let viewer_choices = same_generation
        .filter(|_| {
            phase == WorkSessionPhase::Active
                && grants.can_control()
                && controller.as_ref().is_some_and(|c| c.is_self)
        })
        .map(|w| w.viewer_choices.clone())
        .unwrap_or_default();

    WorkHostState {
        generation: status.generation,
        revision: status.revision,
        phase,
        readiness,
        grants,
        controller,
        viewers,
        local_role: local_role.unwrap_or(WorkRole::None),
        viewer_choices,
        presentation,
        active_display_id,
        recent_workspaces: previous
            .map(|p| p.recent_workspaces.clone())
            .unwrap_or_default(),
        apps,
        processes,
        terminal,
        displays,
        saved_layouts: if capabilities.saved_layouts {
            previous
                .map(|p| p.saved_layouts.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        },
        peripherals,
        device_settings,
        capabilities,
        shared_folders,
        file_browser,
        drive_mounts,
        file_offers,
        transfers,
        quality_mode: previous.map(|p| p.quality_mode).unwrap_or_default(),
        lossless_compat: previous
            .map(|p| p.lossless_compat.clone())
            .unwrap_or_default(),
        battery_saver: previous.is_some_and(|p| p.battery_saver),
        resource_profile: previous.map(|p| p.resource_profile).unwrap_or_default(),
        video_limits: status.capabilities.video_limits.map(|limits| {
            let profile = match limits.profile {
                VideoProfile::Balanced => WorkResourceProfile::Balanced,
                VideoProfile::ProtectLocalGaming => WorkResourceProfile::ProtectLocalGaming,
                VideoProfile::WorkstationPriority => WorkResourceProfile::WorkstationPriority,
                VideoProfile::Custom => WorkResourceProfile::Custom,
            };
            (profile, limits.target_fps, limits.target_bitrate_kbps)
        }),
        custom_caps: previous.map(|p| p.custom_caps).unwrap_or_default(),
        telemetry,
        diagnostics,
        status_notice,
        input_release_shortcut: WORK_RELEASE_INPUT_SHORTCUT.to_owned(),
        recording_active,
        sharing_active,
    }
}

/// Projects host `WorkstationCapabilities` into UI capability flags.
pub fn map_capabilities(caps: WorkstationCapabilities) -> WorkUiCapabilities {
    WorkUiCapabilities {
        security_key: caps.security_key,
        wheel_input: caps.wheel_input,
        pen_input: caps.pen_input,
        clipboard_image: caps.clipboard_image,
        files_download: caps.files_download,
        multi_app: caps.multi_app,
        microphone: caps.microphone,
        desktop_presentation: caps.desktop_presentation,
        browser_code_expiry: caps.browser_code_expiry,
        // 8.0 hosts expose single-panel Decision 1A display controls and do not
        // yet back multi-display topology, host quality/resource sliders, saved
        // layouts, OS drive mounts, or desktop app shortcuts.
        multi_display: false,
        host_quality_controls: false,
        host_resource_controls: false,
        saved_layouts: false,
        drive_mounts: false,
        app_shortcuts: false,
    }
}

/// Applies a validated `FilesOperation::ListShares` reply into `work.shared_folders`.
pub fn apply_shares_reply(work: &mut WorkHostState, reply: &FilesReply) {
    let policy_changed = work.file_browser.policy_revision != 0
        && work.file_browser.policy_revision != reply.policy_revision;
    work.file_browser.policy_revision = reply.policy_revision;
    work.file_browser.loading = false;
    work.file_browser.error = None;
    work.shared_folders = reply
        .shares
        .iter()
        .map(|s| WorkSharedFolder {
            id: s.share_id.to_string(),
            share_id: s.share_id,
            name: s.name.clone(),
            read_only: s.read_only,
            // Listed shares are remote browsing/transfer targets, not OS-mounted drives.
            mounted: false,
        })
        .collect();
    if let Some(active_id) = work.file_browser.active_share_id {
        if let Some(share) = work.shared_folders.iter().find(|s| s.share_id == active_id) {
            work.file_browser.active_share_name = share.name.clone();
            work.file_browser.active_share_read_only = share.read_only;
            if policy_changed {
                work.file_browser.entries.clear();
                work.file_browser.breadcrumbs.clear();
                work.file_browser.next_cursor = None;
            }
        } else {
            work.file_browser = WorkFileBrowserState {
                policy_revision: reply.policy_revision,
                ..WorkFileBrowserState::default()
            };
        }
    }
}

/// Applies a validated `FilesOperation::ListDirectory` reply into `work.file_browser`.
///
/// Unknown shares default strictly to `read_only = true`. If `policy_revision`
/// advanced during pagination (`append == true`), the stale listing is cleared
/// rather than mixing entries across revisions, and
/// [`DirectoryReplyOutcome::PolicyRevisionChanged`] is returned so the caller
/// can invalidate and re-list cleanly.
pub fn apply_directory_reply(
    work: &mut WorkHostState,
    share_id: u64,
    parent_entry: Option<u64>,
    append: bool,
    reply: &FilesReply,
) -> DirectoryReplyOutcome {
    let (share_name, read_only) = work
        .shared_folders
        .iter()
        .find(|s| s.share_id == share_id)
        .map(|s| (s.name.clone(), s.read_only))
        .unwrap_or_else(|| (format!("#{share_id}"), true));

    let same_share = work.file_browser.active_share_id == Some(share_id);
    let same_parent = work.file_browser.current_parent_entry() == parent_entry;
    // H7: Never append a delayed pagination page from share A / folder A onto share B / folder B!
    if append && (!same_share || !same_parent) {
        return DirectoryReplyOutcome::StaleTarget;
    }
    let policy_changed = work.file_browser.policy_revision != 0
        && work.file_browser.policy_revision != reply.policy_revision;
    if !same_share {
        work.file_browser.breadcrumbs.clear();
    }
    work.file_browser.active_share_id = Some(share_id);
    work.file_browser.active_share_name = share_name;
    work.file_browser.active_share_read_only = read_only;
    work.file_browser.policy_revision = reply.policy_revision;
    work.file_browser.loading = false;
    work.file_browser.error = None;

    if append && policy_changed {
        // Never stitch paginated entries across a host policy revision boundary.
        work.file_browser.entries.clear();
        work.file_browser.next_cursor = None;
        return DirectoryReplyOutcome::PolicyRevisionChanged;
    }

    work.file_browser.next_cursor = reply.next_cursor.clone();

    if !append {
        if policy_changed {
            work.file_browser.breadcrumbs.clear();
        }
        match parent_entry {
            None => work.file_browser.breadcrumbs.clear(),
            Some(target_id) => {
                if let Some(pos) = work
                    .file_browser
                    .breadcrumbs
                    .iter()
                    .position(|c| c.entry_id == Some(target_id))
                {
                    work.file_browser.breadcrumbs.truncate(pos + 1);
                } else {
                    let label = work
                        .file_browser
                        .entries
                        .iter()
                        .find(|e| e.entry_id == target_id)
                        .map(|e| e.name.clone())
                        .unwrap_or_else(|| format!("#{target_id}"));
                    work.file_browser.breadcrumbs.push(WorkBrowseBreadcrumb {
                        entry_id: Some(target_id),
                        label,
                    });
                }
            }
        }
        work.file_browser.entries.clear();
    }

    for entry in &reply.entries {
        work.file_browser.entries.push(WorkBrowseEntry {
            entry_id: entry.entry_id,
            name: entry.name.clone(),
            is_dir: entry.is_dir,
            size_bytes: entry.size,
            version: entry.version,
            modified_label: format_unix_ms_label(entry.modified_unix_ms),
            has_sha256: entry.sha256.is_some(),
        });
    }
    if policy_changed {
        DirectoryReplyOutcome::PolicyRevisionChanged
    } else {
        DirectoryReplyOutcome::Applied
    }
}

/// Surfaces a structured `SessionReply::Refused` message truthfully in [`WorkHostState`]
/// without falling back to GameStream or ordinary Desktop.
/// A known `code` has Nightjar's own sentence, which is drawn in the user's language.
pub fn apply_refusal(
    work: &mut WorkHostState,
    reason: RefusalReason,
    code: Option<&str>,
    message: &str,
) {
    let resolved_code = code.or_else(|| {
        nightjar_core::http::native_api::workstation_refusals::code_for(message.trim())
    });
    let text = if let Some(words) = resolved_code.and_then(super::refusal_words::refusal_words) {
        words.to_owned()
    } else if message.trim().is_empty() {
        default_refusal_message(reason).to_owned()
    } else {
        message.trim().to_owned()
    };
    work.status_notice = Some(text.clone());
    if reason == RefusalReason::NotActive && work.phase == WorkSessionPhase::Active {
        work.phase = WorkSessionPhase::Blocked;
    }
    work.diagnostics.healthy = false;
    work.diagnostics.summary = text;
}

/// Surfaces an HTTP or transport error truthfully in [`WorkHostState`] without falling back.
pub fn apply_error(work: &mut WorkHostState, error: &str) {
    let text = error.trim();
    if text.is_empty() {
        return;
    }
    let lead = text.split_once("\n\n").map_or(text, |(lead, _)| lead);
    let shown = nightjar_core::http::native_api::workstation_refusals::code_for(lead)
        .and_then(super::refusal_words::refusal_words)
        .unwrap_or(text);
    work.status_notice = Some(shown.to_owned());
    work.diagnostics.healthy = false;
    work.diagnostics.summary = shown.to_owned();
}

pub fn default_refusal_message(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::NotActive => en("The second desktop isn’t active on this PC."),
        RefusalReason::AlreadyAttached => en("This device is already connected to the second desktop."),
        RefusalReason::StaleAttachment => en("Your connection to the second desktop expired."),
        RefusalReason::NotPermitted => en("This device's second desktop grant does not allow that action."),
        RefusalReason::WanNotGranted => en("This device can’t use the second desktop over the internet."),
        RefusalReason::RevisionConflict => {
            en("The second desktop changed on the PC before your request arrived.")
        }
        RefusalReason::ConfirmRequired => en("Explicit confirmation is required for this action."),
        RefusalReason::ApprovalRequired => en("Approve this device on the PC to connect."),
        RefusalReason::InvalidRequest => en("The PC declined this second desktop request."),
        RefusalReason::Unknown => en("The PC declined this second desktop request."),
    }
}

/// Refusals in the PC's own words, which `tr` finds again wherever they show.
const _: [&str; 2] = [
    en("The second desktop didn't start, because its program opened no window that can be shown. Try again."),
    en(
        "The second desktop is still running on the PC, but none of its windows can be shown right now. Try again in a moment.",
    ),
];

pub fn map_phase(phase: WorkPhase, generation: u64) -> WorkSessionPhase {
    match phase {
        WorkPhase::Active => WorkSessionPhase::Active,
        WorkPhase::Detached => WorkSessionPhase::Detached,
        WorkPhase::Blocked | WorkPhase::Unknown => WorkSessionPhase::Blocked,
        WorkPhase::Ended => {
            if generation == 0 {
                WorkSessionPhase::Idle
            } else {
                WorkSessionPhase::Ended
            }
        }
    }
}

pub fn map_role(role: WireRole) -> WorkRole {
    match role {
        WireRole::Control => WorkRole::Control,
        WireRole::Viewer => WorkRole::Viewer,
        WireRole::Unknown => WorkRole::None,
    }
}

pub fn map_peripheral_class(class: WirePeripheral) -> Option<PeripheralClass> {
    match class {
        WirePeripheral::Playback => Some(PeripheralClass::Playback),
        WirePeripheral::Microphone => Some(PeripheralClass::Microphone),
        WirePeripheral::Webcam => Some(PeripheralClass::Webcam),
        WirePeripheral::Printer => Some(PeripheralClass::Printer),
        WirePeripheral::Usb => Some(PeripheralClass::Usb),
        WirePeripheral::Tablet => Some(PeripheralClass::Tablet),
        WirePeripheral::SecurityKey => Some(PeripheralClass::SecurityKey),
        WirePeripheral::Unknown => None,
    }
}

pub fn map_orientation(orientation: WorkOrientation) -> DisplayOrientation {
    match orientation {
        WorkOrientation::Landscape | WorkOrientation::Unknown => DisplayOrientation::Landscape,
        WorkOrientation::Portrait => DisplayOrientation::Portrait,
        WorkOrientation::LandscapeFlipped => DisplayOrientation::LandscapeFlipped,
        WorkOrientation::PortraitFlipped => DisplayOrientation::PortraitFlipped,
    }
}

pub fn entry_to_workspace_display(entry: &WorkDisplayEntry) -> WorkspaceDisplay {
    WorkspaceDisplay {
        id: entry.id,
        x: entry.x,
        y: entry.y,
        width: entry.width,
        height: entry.height,
        scale_pct: entry.scale_pct,
        orientation: match entry.orientation {
            DisplayOrientation::Landscape => WorkspaceOrientation::Landscape,
            DisplayOrientation::Portrait => WorkspaceOrientation::Portrait,
            DisplayOrientation::LandscapeFlipped => WorkspaceOrientation::LandscapeFlipped,
            DisplayOrientation::PortraitFlipped => WorkspaceOrientation::PortraitFlipped,
        },
        primary: entry.primary,
    }
}

pub fn work_display_to_entry(display: &WorkDisplay, _index: usize) -> WorkDisplayEntry {
    WorkDisplayEntry {
        id: display.id,
        // Left empty so desktop-ui renders localized "Display {0}" labels.
        label: String::new(),
        x: display.x,
        y: display.y,
        width: display.width,
        height: display.height,
        scale_pct: display.scale_pct,
        orientation: map_orientation(display.orientation),
        primary: display.primary,
        refresh_hz: 60,
    }
}

fn map_grants(caller: &CallerStatus, previous: Option<&WorkGrants>) -> WorkGrants {
    let mut peripherals = BTreeSet::new();
    if caller.control {
        for class in &caller.peripherals {
            if let Some(mapped) = map_peripheral_class(*class) {
                peripherals.insert(mapped);
            }
        }
    }
    let view =
        caller.role == WireRole::Viewer || caller.role == WireRole::Control || caller.control;
    WorkGrants {
        view,
        control: caller.control,
        wan: caller.wan,
        terminal: caller.control && caller.terminal,
        clipboard_read: caller.control && caller.clipboard_read,
        clipboard_write: caller.control && caller.clipboard_write,
        files_read: caller.control && caller.files_read,
        files_write: caller.control && caller.files_write,
        mounts: false,
        notifications: caller.control && caller.notifications,
        approval_required: caller.approval_required,
        local_auth_required: previous.is_some_and(|p| p.local_auth_required),
        peripherals,
    }
}

fn member_label(name: &str, away: bool) -> String {
    if away {
        format!("{name} · {}", tr("Offline"))
    } else {
        name.to_owned()
    }
}

fn project_viewers(status: &Status, detailed: Option<&Viewers>) -> Vec<WorkMember> {
    // B5: Never resurrect disconnected viewers from a stale cached `Viewers` reply once
    // authoritative `status.viewers` is empty or has advanced past `detailed.revision`.
    if status.viewers.is_empty() {
        return Vec::new();
    }
    // Device labels are not identities: paired clients can share a label and a device can be
    // renamed. Viewer rows therefore never claim to be this device from a display-name match;
    // the local participant identity comes only from the authoritative attachment ticket role.
    if let Some(viewers) = detailed
        && viewers.generation == status.generation
        && viewers.revision >= status.revision
    {
        return viewers
            .viewers
            .iter()
            .map(|entry| WorkMember {
                visit_id: entry.visit,
                device: member_label(&entry.device, entry.away),
                role: map_role(entry.role),
                is_self: false,
                since_label: format_since(entry.since_unix_ms),
            })
            .collect();
    }
    status
        .viewers
        .iter()
        .map(|member: &MemberSummary| WorkMember {
            visit_id: 0,
            device: member_label(&member.device, member.away),
            role: map_role(member.role),
            is_self: false,
            since_label: format_since(member.since_unix_ms),
        })
        .collect()
}

fn project_displays(
    displays: Option<&Displays>,
    previous: Option<&WorkHostState>,
    multi_display: bool,
) -> Vec<WorkDisplayEntry> {
    if let Some(displays) = displays {
        let prev_by_id: BTreeMap<u64, &WorkDisplayEntry> = previous
            .map(|p| p.displays.iter().map(|d| (d.id, d)).collect())
            .unwrap_or_default();
        return displays
            .displays
            .iter()
            .enumerate()
            .map(|(idx, d)| {
                let mut entry = work_display_to_entry(d, idx);
                if let Some(old) = prev_by_id.get(&d.id) {
                    if !old.label.is_empty() {
                        entry.label = old.label.clone();
                    }
                    if old.refresh_hz > 0 {
                        entry.refresh_hz = old.refresh_hz;
                    }
                }
                if !multi_display && displays.displays.len() == 1 {
                    entry.normalize_single_panel();
                } else {
                    entry.ensure_valid_dimensions();
                }
                entry
            })
            .collect();
    }
    previous.map(|p| p.displays.clone()).unwrap_or_default()
}

fn project_apps(
    apps: Option<&Apps>,
    previous: Option<&WorkHostState>,
    app_shortcuts: bool,
) -> Vec<WorkAppEntry> {
    if let Some(apps) = apps {
        let prev_by_id: BTreeMap<u64, &WorkAppEntry> = previous
            .map(|p| p.apps.iter().map(|a| (a.app_id, a)).collect())
            .unwrap_or_default();
        return apps
            .apps
            .iter()
            .map(|app| {
                let old = prev_by_id.get(&app.app_id);
                WorkAppEntry {
                    app_id: app.app_id,
                    // Empty fallback renders localized "App #{0}" in desktop-ui.
                    name: old.map(|a| a.name.clone()).unwrap_or_default(),
                    // Empty fallback renders localized "Workstation" in desktop-ui.
                    category: old.map(|a| a.category.clone()).unwrap_or_default(),
                    pinned: old.is_some_and(|a| a.pinned),
                    state: match app.state {
                        AppState::Closed => AppLaunchState::Closed,
                        AppState::Preparing => AppLaunchState::Preparing,
                        AppState::Running => AppLaunchState::Running,
                        AppState::Uncertain | AppState::Unknown => AppLaunchState::Uncertain,
                    },
                    presentation: app.presentation,
                    handoff: old
                        .map(|a| a.handoff.clone())
                        .unwrap_or(AppHandoffPolicy::SeparateInstanceOnly),
                    can_create_shortcut: app_shortcuts && old.is_none_or(|a| a.can_create_shortcut),
                }
            })
            .collect();
    }
    previous.map(|p| p.apps.clone()).unwrap_or_default()
}

fn project_manage(
    manage: Option<&Manage>,
    grants: &WorkGrants,
    previous: Option<&WorkHostState>,
) -> (
    Vec<WorkProcessEntry>,
    Vec<WorkPeripheralDevice>,
    WorkTerminalState,
) {
    let Some(manage) = manage else {
        return (
            previous.map(|p| p.processes.clone()).unwrap_or_default(),
            previous.map(|p| p.peripherals.clone()).unwrap_or_default(),
            previous.map(|p| p.terminal.clone()).unwrap_or_default(),
        );
    };

    let processes = manage
        .processes
        .iter()
        .map(|proc| {
            let kind = match proc.kind {
                ProcessKind::App | ProcessKind::Unknown => WorkProcessKind::App,
                ProcessKind::Worker => WorkProcessKind::Worker,
            };
            WorkProcessEntry {
                pid: proc.pid,
                created_unix_ms: proc.created_unix_ms,
                // Empty fallback renders localized "Work app (PID {0})" / "Workstation worker (PID {0})".
                label: String::new(),
                kind,
                cpu_pct: None,
                memory_mib: None,
                can_terminate: grants.can_control() && kind == WorkProcessKind::App,
            }
        })
        .collect();

    let prev_periph: BTreeMap<u64, &WorkPeripheralDevice> = previous
        .map(|p| p.peripherals.iter().map(|d| (d.id, d)).collect())
        .unwrap_or_default();
    let peripherals = manage
        .peripherals
        .iter()
        .filter_map(|p| {
            let class = map_peripheral_class(p.class)?;
            let old = prev_periph.get(&p.id);
            Some(WorkPeripheralDevice {
                id: p.id,
                class,
                // Empty fallback renders localized "{class} #{id}" in desktop-ui.
                name: old.map(|d| d.name.clone()).unwrap_or_default(),
                attached: p.attached,
                active_recording: p.attached && class.is_recording_class(),
                remembered: old.is_some_and(|d| d.remembered),
            })
        })
        .collect();

    let terminal = match manage.terminal {
        Some(term) => WorkTerminalState {
            running: true,
            app_id: Some(term.app_id),
            // Left None so desktop-ui renders localized "Running (app #{0})".
            note: None,
        },
        None => WorkTerminalState::default(),
    };

    (processes, peripherals, terminal)
}

fn project_device_settings(
    grants: &WorkGrants,
    privacy_verified: bool,
    previous: Option<&WorkDeviceSettings>,
) -> WorkDeviceSettings {
    let prev = previous.cloned().unwrap_or_default();
    WorkDeviceSettings {
        clipboard_read_enabled: grants.can_clipboard_read() && prev.clipboard_read_enabled,
        clipboard_write_enabled: grants.can_clipboard_write() && prev.clipboard_write_enabled,
        notifications_enabled: grants.control && grants.notifications && prev.notifications_enabled,
        remember_identities_opt_in: prev.remember_identities_opt_in,
        privacy_verified,
        mic_muted: prev.mic_muted,
    }
}

fn map_telemetry(t: WireTelemetry) -> WorkTelemetry {
    WorkTelemetry {
        // Left empty so desktop-ui renders localized "Workstation only".
        scope_label: String::new(),
        cpu_pct: None,
        gpu_pct: None,
        vram_used_mib: None,
        vram_total_mib: None,
        ram_used_mib: None,
        ram_total_mib: None,
        bandwidth_kbps: t.bitrate_kbps,
        video_fps: t.video_rate_millihz as f32 / 1000.0,
        encode_ms: None,
        sample_age_ms: t.sample_age_ms,
        contention_throttled: false,
    }
}

fn project_readiness(status: &Status, phase: WorkSessionPhase) -> WorkReadiness {
    let isolation_verified = status.ready && phase != WorkSessionPhase::Blocked;
    // Leave prose strings empty so desktop-ui localizes every readiness summary,
    // check item, and recovery instruction through `tr`/`trf`.
    WorkReadiness {
        ready: status.ready,
        summary: String::new(),
        windows_edition: String::new(),
        session_provider: String::new(),
        encoder: String::new(),
        isolation_verified,
        display_count: status.displays,
        webauthn_channel_bound: false,
        checks: Vec::new(),
        next_step: None,
    }
}

fn project_diagnostics(
    status: &Status,
    phase: WorkSessionPhase,
    path_label: Option<&str>,
    previous: Option<&WorkHostState>,
) -> ConnectionDiagnostic {
    let healthy = status.ready && phase != WorkSessionPhase::Blocked;
    let path_label = path_label
        .map(ToOwned::to_owned)
        .or_else(|| previous.map(|p| p.diagnostics.path_label.clone()))
        .unwrap_or_else(|| en("Paired TLS 1.3 (rubylight-work/1)").to_owned());
    // Leave default summary and recovery steps empty so desktop-ui localizes them
    // cleanly; explicit host refusals/transport errors populate `summary`.
    ConnectionDiagnostic {
        path_label,
        healthy,
        summary: String::new(),
        recovery_steps: Vec::new(),
    }
}

fn format_since(since_unix_ms: u64) -> String {
    if since_unix_ms == 0 {
        String::new()
    } else {
        en("Connected").to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_status(phase: WorkPhase, ready: bool, control: bool) -> Status {
        Status {
            revision: 7,
            generation: 42,
            phase,
            ready,
            controller: Some(MemberSummary {
                away: false,
                role: WireRole::Control,
                device: "ThinkPad".into(),
                since_unix_ms: 1_700_000_000_000,
            }),
            viewers: vec![MemberSummary {
                away: false,
                role: WireRole::Viewer,
                device: "Retroid".into(),
                since_unix_ms: 1_700_000_005_000,
            }],
            caller: CallerStatus {
                role: if control {
                    WireRole::Control
                } else {
                    WireRole::Viewer
                },
                wan: false,
                control,
                terminal: false,
                clipboard_read: true,
                clipboard_write: false,
                files_read: true,
                files_write: false,
                notifications: true,
                approval_required: true,
                peripherals: vec![WirePeripheral::Playback, WirePeripheral::Microphone],
            },
            displays: 2,
            apps: 1,
            peripherals_attached: 1,
            telemetry: Some(WireTelemetry {
                video_rate_millihz: 60_000,
                bitrate_kbps: 24_000,
                sample_age_ms: 15,
            }),
            capabilities: WorkstationCapabilities::default(),
            disconnected: None,
            ending: false,
        }
    }

    #[test]
    fn video_limits_are_read_only_and_follow_the_current_host_answer() {
        let mut status = sample_status(WorkPhase::Active, true, true);
        let extras = WorkExtras::default();
        status.capabilities.video_limits =
            Some(nightjar_core::http::native_api::workstation::VideoLimits {
                profile: VideoProfile::Custom,
                target_fps: 50,
                target_bitrate_kbps: 18_000,
            });
        let shown = project_if_offered(true, Some(&status), None, &extras, "PC").unwrap();
        assert_eq!(
            shown.video_limits,
            Some((WorkResourceProfile::Custom, 50, 18_000))
        );
        assert!(!shown.capabilities.host_resource_controls);
        status.capabilities.video_limits = None;
        let next = project_if_offered(true, Some(&status), Some(&shown), &extras, "PC").unwrap();
        assert!(next.video_limits.is_none());
    }

    #[test]
    fn strict_gate_returns_none_without_capability_or_status() {
        let status = sample_status(WorkPhase::Active, true, true);
        let extras = WorkExtras::default();
        assert!(project_if_offered(false, Some(&status), None, &extras, "ThinkPad").is_none());
        assert!(project_if_offered(true, None, None, &extras, "ThinkPad").is_none());
        let projected =
            project_if_offered(true, Some(&status), None, &extras, "ThinkPad").expect("projected");
        assert_eq!(projected.generation, 42);
        assert_eq!(projected.revision, 7);
        assert_eq!(projected.phase, WorkSessionPhase::Active);
        assert!(!projected.self_is_controller());
        assert!(projected.grants.can_control());
        assert!(!projected.grants.can_open_terminal());
        assert!(projected.grants.has_peripheral(PeripheralClass::Playback));
        assert!(projected.grants.has_peripheral(PeripheralClass::Microphone));
        assert_eq!(
            projected.input_release_shortcut,
            WORK_RELEASE_INPUT_SHORTCUT
        );
    }

    #[test]
    fn a_locked_pc_is_the_reason_until_the_device_is_back() {
        let extras = WorkExtras::default();
        let mut status = sample_status(WorkPhase::Detached, true, true);
        status.disconnected = Some(Disconnected::PcLocked);
        let away = project_work_host_state(None, &status, &extras);
        assert_eq!(away.status_notice.as_deref(), Some("The PC was locked."));

        status.disconnected = Some(Disconnected::Unknown);
        let other = project_work_host_state(None, &status, &extras);
        assert_eq!(other.status_notice, None);

        let mut back = sample_status(WorkPhase::Active, true, true);
        back.revision += 1;
        let back = project_work_host_state(Some(&away), &back, &extras);
        assert_eq!(back.status_notice, None);
        status.ending = true;
        let ending = project_work_host_state(Some(&back), &status, &WorkExtras::default());
        assert_eq!(
            ending.status_notice.as_deref(),
            Some("The second desktop is ending on the PC.")
        );
        status.ending = false;
        let over = project_work_host_state(Some(&ending), &status, &WorkExtras::default());
        assert_eq!(over.status_notice, None);
    }

    #[test]
    fn paused_browsers_keep_their_names_and_are_marked_offline() {
        let mut status = sample_status(WorkPhase::Active, true, true);
        let controller = status.controller.as_mut().unwrap();
        controller.away = true;
        let expected = format!("{} · {}", controller.device, tr("Offline"));
        status.viewers[0].away = true;
        let work = project_work_host_state(None, &status, &WorkExtras::default());
        assert_eq!(work.controller.unwrap().device, expected);
        assert!(work.viewers[0].device.ends_with(tr("Offline")));
        assert!(!work.viewers[0].is_self);
    }

    #[test]
    fn a_matching_device_name_never_substitutes_for_the_attached_role() {
        let status = sample_status(WorkPhase::Active, true, true);
        for role in [None, Some(WorkRole::Viewer), Some(WorkRole::Control)] {
            let extras = WorkExtras {
                local_role: role,
                ..Default::default()
            };
            let work = project_work_host_state(None, &status, &extras);
            assert_eq!(work.self_is_controller(), role == Some(WorkRole::Control));
        }
    }

    #[test]
    fn viewer_rows_never_derive_self_identity_from_duplicate_or_renamed_labels() {
        use nightjar_core::http::native_api::workstation::{ViewerEntry, Viewers};
        use nightjar_desktop_ui::ui::work::WorkRole as UiRole;

        let mut status = sample_status(WorkPhase::Active, true, false);
        status.viewers = vec![
            MemberSummary {
                away: false,
                role: WireRole::Viewer,
                device: "Retroid".into(),
                since_unix_ms: 1_700_000_005_000,
            },
            MemberSummary {
                away: false,
                role: WireRole::Viewer,
                device: "Retroid".into(),
                since_unix_ms: 1_700_000_006_000,
            },
        ];
        let detailed = Viewers {
            revision: status.revision,
            generation: status.generation,
            request_id: 1,
            invitees: None,
            viewers: vec![
                ViewerEntry {
                    away: false,
                    visit: 41,
                    role: WireRole::Viewer,
                    device: "Retroid".into(),
                    since_unix_ms: 1_700_000_005_000,
                },
                ViewerEntry {
                    away: false,
                    visit: 42,
                    role: WireRole::Viewer,
                    device: "Retroid".into(),
                    since_unix_ms: 1_700_000_015_000,
                },
            ],
        };
        let extras = WorkExtras {
            local_role: Some(WorkRole::Viewer),
            viewers: Some(detailed),
            ..Default::default()
        };
        let work = project_work_host_state(None, &status, &extras);
        assert_eq!(work.local_role, UiRole::Viewer);
        assert!(work.self_is_viewer());
        assert_eq!(work.viewers.len(), 2);
        assert!(
            work.viewers.iter().all(|viewer| !viewer.is_self),
            "duplicate labels or renamed devices must never fabricate a self viewer row"
        );
        // Without an authoritative viewer role, matching names never create a viewer role or row.
        for role in [None, Some(WorkRole::Control)] {
            let extras = WorkExtras {
                local_role: role,
                viewers: None,
                ..Default::default()
            };
            let work = project_work_host_state(None, &status, &extras);
            assert!(!work.self_is_viewer());
            assert!(work.viewers.iter().all(|viewer| !viewer.is_self));
        }
        for (phase, ready) in [(WorkPhase::Ended, false), (WorkPhase::Blocked, false)] {
            let mut terminal = sample_status(phase, ready, false);
            terminal.viewers.clear();
            let work = project_work_host_state(
                None,
                &terminal,
                &WorkExtras {
                    local_role: Some(WorkRole::Viewer),
                    ..Default::default()
                },
            );
            assert!(
                !work.self_is_viewer(),
                "a retired/blocked ticket role must not leave a spurious viewer role"
            );
        }
    }

    #[test]
    fn paired_choices_do_not_cross_a_role_grant_or_generation_change() {
        use nightjar_desktop_ui::ui::work::ViewerChoices;
        let mut status = sample_status(WorkPhase::Active, true, true);
        let mut extras = WorkExtras {
            local_role: Some(WorkRole::Control),
            ..Default::default()
        };
        let mut prev = project_work_host_state(None, &status, &extras);
        prev.viewer_choices = ViewerChoices::Devices(Vec::new());
        let project =
            |s: &Status, e: &WorkExtras| project_work_host_state(Some(&prev), s, e).viewer_choices;
        assert_eq!(project(&status, &extras), prev.viewer_choices);
        extras.local_role = Some(WorkRole::Viewer);
        assert_eq!(project(&status, &extras), ViewerChoices::Unloaded);
        extras.local_role = Some(WorkRole::Control);
        status.generation += 1;
        assert_eq!(project(&status, &extras), ViewerChoices::Unloaded);
        let no_control = sample_status(WorkPhase::Active, true, false);
        assert_eq!(project(&no_control, &extras), ViewerChoices::Unloaded);
    }

    #[test]
    fn viewer_role_never_gains_control_or_peripheral_grants() {
        let status = sample_status(WorkPhase::Active, true, false);
        let projected = project_work_host_state(None, &status, &WorkExtras::default());
        assert!(!projected.grants.can_control());
        assert!(projected.grants.can_watch());
        assert!(projected.grants.peripherals.is_empty());
        assert!(!projected.grants.can_clipboard_read());
        assert!(!projected.grants.can_files_read());
    }

    #[test]
    fn blocked_and_refusal_preserve_truthful_status_without_fallback() {
        let status = sample_status(WorkPhase::Blocked, false, true);
        let mut projected = project_work_host_state(None, &status, &WorkExtras::default());
        assert_eq!(projected.phase, WorkSessionPhase::Blocked);
        assert!(!projected.readiness.isolation_verified);

        apply_refusal(
            &mut projected,
            RefusalReason::ApprovalRequired,
            None,
            "Approve this device on the PC first.",
        );
        assert_eq!(
            projected.status_notice.as_deref(),
            Some("Approve this device on the PC first.")
        );
        assert!(!projected.diagnostics.healthy);
        apply_refusal(
            &mut projected,
            RefusalReason::ApprovalRequired,
            Some("approval_cooldown"),
            "old host text",
        );
        assert_eq!(
            projected.status_notice.as_deref(),
            Some("The PC declined. Wait 60 seconds before asking again.")
        );
        // A known code is said in Nightjar's words, an unknown one in the PC's.
        apply_refusal(
            &mut projected,
            RefusalReason::NotActive,
            Some("not_running"),
            "the PC's words",
        );
        assert_eq!(
            projected.status_notice.as_deref(),
            Some("The second desktop isn’t running on this PC.")
        );
        apply_refusal(
            &mut projected,
            RefusalReason::NotActive,
            Some("from_a_newer_pc"),
            "the PC's words",
        );
        assert_eq!(projected.status_notice.as_deref(), Some("the PC's words"));
    }

    #[test]
    fn the_pcs_words_about_missing_windows_show_translated() {
        use nightjar_desktop_config::strings::{Lang, translate};
        let status = sample_status(WorkPhase::Detached, true, true);
        for (said, german) in [
            (
                "The second desktop didn't start, because its program opened no window that can be shown. Try again.",
                "Der zweite Desktop ist nicht gestartet, weil",
            ),
            (
                "The second desktop is still running on the PC, but none of its windows can be shown right now. Try again in a moment.",
                "Der zweite Desktop läuft auf dem PC weiter, aber",
            ),
        ] {
            let mut work = project_work_host_state(None, &status, &WorkExtras::default());
            apply_refusal(&mut work, RefusalReason::RevisionConflict, None, said);
            let shown = work.status_notice.unwrap();
            assert!(translate(Lang::De, &shown).starts_with(german), "{shown}");
        }
    }

    #[test]
    fn idle_and_detached_hosts_project_truthfully_across_ready_and_legacy_hosts() {
        // Verified idle host (generation 0, ready=true, 0 running displays).
        let mut idle_ready = sample_status(WorkPhase::Ended, true, true);
        idle_ready.generation = 0;
        idle_ready.controller = None;
        idle_ready.viewers.clear();
        idle_ready.displays = 0;
        idle_ready.telemetry = None;
        let projected = project_work_host_state(None, &idle_ready, &WorkExtras::default());
        assert_eq!(projected.phase, WorkSessionPhase::Idle);
        assert!(projected.readiness.ready);
        assert!(projected.readiness.isolation_verified);
        assert_eq!(projected.readiness.display_count, 0);
        assert!(projected.diagnostics.healthy);

        // Rubylight 8.0.0 idle host (generation 0, ready=false): still maps to Idle without
        // fabricating isolation_verified.
        let mut idle_legacy = idle_ready.clone();
        idle_legacy.ready = false;
        let projected_legacy = project_work_host_state(None, &idle_legacy, &WorkExtras::default());
        assert_eq!(projected_legacy.phase, WorkSessionPhase::Idle);
        assert!(!projected_legacy.readiness.ready);
        assert!(!projected_legacy.readiness.isolation_verified);

        // Verified detached host (ready=true) keeps Detached + isolation_verified.
        let mut detached_ready = sample_status(WorkPhase::Detached, true, true);
        detached_ready.controller = None;
        let projected_detached =
            project_work_host_state(None, &detached_ready, &WorkExtras::default());
        assert_eq!(projected_detached.phase, WorkSessionPhase::Detached);
        assert!(projected_detached.readiness.ready);
        assert!(projected_detached.readiness.isolation_verified);

        // Cached Displays/Apps/Manage snapshots from an old running generation must never
        // survive into Ended, Idle, Blocked, or a newer generation.
        let stale_extras = WorkExtras {
            displays: Some(Displays {
                revision: 7,
                generation: 42,
                request_id: 1,
                displays: vec![WorkDisplay {
                    id: 1,
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    scale_pct: 100,
                    orientation: WorkOrientation::Landscape,
                    primary: true,
                }],
            }),
            ..Default::default()
        };
        let ended_after_gen42 = sample_status(WorkPhase::Ended, true, true);
        let projected_ended = project_work_host_state(None, &ended_after_gen42, &stale_extras);
        assert_eq!(projected_ended.phase, WorkSessionPhase::Ended);
        assert!(projected_ended.displays.is_empty());

        let projected_idle = project_work_host_state(None, &idle_ready, &stale_extras);
        assert_eq!(projected_idle.phase, WorkSessionPhase::Idle);
        assert!(projected_idle.displays.is_empty());

        let mut next_gen_active = sample_status(WorkPhase::Active, true, true);
        next_gen_active.generation = 43;
        let projected_next_gen = project_work_host_state(None, &next_gen_active, &stale_extras);
        assert!(projected_next_gen.displays.is_empty());
    }

    #[test]
    fn security_key_peripheral_class_and_capabilities_project_for_controller_only() {
        assert_eq!(
            map_peripheral_class(WirePeripheral::SecurityKey),
            Some(PeripheralClass::SecurityKey)
        );

        let mut status = sample_status(WorkPhase::Active, true, true);
        status.caller.peripherals.push(WirePeripheral::SecurityKey);
        status.capabilities.security_key = false;
        assert!(!security_key_channel_ready(&status));
        let unverified = project_work_host_state(None, &status, &WorkExtras::default());
        assert!(
            unverified
                .grants
                .has_peripheral(PeripheralClass::SecurityKey)
        );
        assert!(!unverified.capabilities.security_key);
        assert!(unverified.readiness.isolation_verified);
        assert_eq!(unverified.readiness.display_count, 2);

        status.capabilities.security_key = true;
        assert!(security_key_channel_ready(&status));
        let verified = project_work_host_state(None, &status, &WorkExtras::default());
        assert!(verified.grants.has_peripheral(PeripheralClass::SecurityKey));
        assert!(verified.capabilities.security_key);
        assert!(verified.readiness.checks.is_empty());

        // Viewers never receive SecurityKey peripheral grants even if the host advertises capability.
        let mut viewer_status = sample_status(WorkPhase::Active, true, false);
        viewer_status
            .caller
            .peripherals
            .push(WirePeripheral::SecurityKey);
        viewer_status.capabilities.security_key = true;
        assert!(!security_key_channel_ready(&viewer_status));
        let viewer = project_work_host_state(None, &viewer_status, &WorkExtras::default());
        assert!(!viewer.grants.has_peripheral(PeripheralClass::SecurityKey));
    }

    #[test]
    fn generation_change_and_blocked_clear_stale_session_data_and_honest_metrics() {
        use nightjar_core::http::native_api::workstation::{FileEntrySummary, ShareSummary};
        use nightjar_desktop_ui::ui::work::{
            TransferDirection, TransferStatus, WorkFileOffer, WorkFileOfferState, WorkFileTransfer,
        };

        let status_gen1 = sample_status(WorkPhase::Active, true, true);
        let mut gen1 = project_work_host_state(None, &status_gen1, &WorkExtras::default());
        assert!(gen1.device_settings.privacy_verified);
        let telemetry = gen1.telemetry.as_ref().expect("telemetry");
        assert!(telemetry.cpu_pct.is_none());
        assert!(telemetry.gpu_pct.is_none());
        assert!(telemetry.encode_ms.is_none());
        assert_eq!(telemetry.bandwidth_kbps, 24_000);

        // Apply shares + unknown share directory reply (H7 + M2).
        apply_shares_reply(
            &mut gen1,
            &FilesReply {
                revision: 1,
                generation: 42,
                request_id: 1,
                policy_revision: 5,
                shares: vec![ShareSummary {
                    share_id: 1,
                    name: "Docs".into(),
                    read_only: false,
                }],
                entries: vec![],
                next_cursor: None,
                entry: None,
                upload: None,
            },
        );
        assert!(!gen1.shared_folders[0].mounted);

        // Unknown share defaults strictly to read-only.
        let outcome = apply_directory_reply(
            &mut gen1,
            999,
            None,
            false,
            &FilesReply {
                revision: 2,
                generation: 42,
                request_id: 2,
                policy_revision: 5,
                shares: vec![],
                entries: vec![FileEntrySummary {
                    entry_id: 10,
                    name: "a.txt".into(),
                    is_dir: false,
                    size: 4,
                    version: 1,
                    modified_unix_ms: 0,
                    sha256: None,
                }],
                next_cursor: Some("c1".into()),
                entry: None,
                upload: None,
            },
        );
        assert_eq!(outcome, DirectoryReplyOutcome::Applied);
        assert!(gen1.file_browser.active_share_read_only);

        // Policy revision advance during append clears stale listing instead of mixing.
        let rev_change = apply_directory_reply(
            &mut gen1,
            999,
            None,
            true,
            &FilesReply {
                revision: 3,
                generation: 42,
                request_id: 3,
                policy_revision: 6,
                shares: vec![],
                entries: vec![],
                next_cursor: None,
                entry: None,
                upload: None,
            },
        );
        assert_eq!(rev_change, DirectoryReplyOutcome::PolicyRevisionChanged);
        assert!(gen1.file_browser.entries.is_empty());

        gen1.file_offers.push(WorkFileOffer {
            offer_id: 1,
            name: "secret.pdf".into(),
            size_bytes: 128,
            source_label: "Clipboard".into(),
            accepted: false,
            state: WorkFileOfferState::Pending,
        });
        gen1.transfers.push(WorkFileTransfer {
            transfer_id: 1,
            name: "secret.pdf".into(),
            direction: TransferDirection::Download,
            origin: nightjar_desktop_ui::ui::work::TransferOrigin::Direct,
            bytes_done: 64,
            bytes_total: 128,
            status: TransferStatus::InProgress,
            integrity_verified: false,
            requires_fresh_consent: false,
            detail: None,
        });

        // Generation change discards all prior session offers/transfers/shares/browser.
        let mut status_gen2 = sample_status(WorkPhase::Active, true, true);
        status_gen2.generation = 43;
        let gen2 = project_work_host_state(Some(&gen1), &status_gen2, &WorkExtras::default());
        assert!(gen2.file_offers.is_empty());
        assert!(gen2.transfers.is_empty());
        assert!(gen2.shared_folders.is_empty());
        assert!(gen2.file_browser.entries.is_empty());

        // Blocked status marks privacy_verified = false.
        let blocked_status = sample_status(WorkPhase::Blocked, false, true);
        let blocked = project_work_host_state(Some(&gen1), &blocked_status, &WorkExtras::default());
        assert!(!blocked.device_settings.privacy_verified);
        assert!(blocked.file_offers.is_empty());
        assert!(blocked.transfers.is_empty());
    }
}
