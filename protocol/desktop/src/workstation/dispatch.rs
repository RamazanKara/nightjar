//! Typed translation from UI [`WorkIntent`]s into validated, idempotent
//! `/api/native/v1/workstation/*` wire requests and local runtime actions.
//!
//! Every outgoing wire request carries a monotonically increasing nonzero
//! `request_id`, carries `expected_generation` / `expected_revision` on session
//! lifecycle mutations, sets explicit `confirm_restart` / `confirm_end` flags
//! only for confirmed intents, and is validated with `request.validate()` before
//! leaving the UI thread.

use nightjar_core::http::native_api::workstation::{
    AppsOperation, AppsRequest, BrowserRequest, ClientDisplay, DisplaysOperation, DisplaysRequest,
    FilesOperation, FilesRequest, MAX_REAUTHORIZE_VIEWERS, ManageOperation, ManageRequest,
    SessionAction, SessionRequest, ViewersOperation, ViewersRequest,
};
use nightjar_desktop_config::strings::{en, tr, trf};
use nightjar_desktop_ui::ui::work::{
    BrowserAction, CustomResourceCaps, PeripheralClass, PresentationMode, TransferDirection,
    TransferOrigin, ViewerChoices, WorkHostState, WorkIntent, WorkQualityMode, WorkResourceProfile,
    WorkSessionPhase, WorkTab,
};

use super::projection::entry_to_workspace_display;

/// Monotonically increasing nonzero request id generator for idempotent Work
/// native API calls.
#[derive(Clone, Debug)]
pub struct RequestIdGenerator {
    next: u64,
}

impl Default for RequestIdGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl RequestIdGenerator {
    pub const fn new() -> Self {
        Self { next: 1 }
    }

    /// Allocates the next strictly increasing nonzero request id.
    pub fn next_id(&mut self) -> Result<u64, &'static str> {
        let id = self.next;
        self.next = id
            .checked_add(1)
            .ok_or(en("Workstation request ID sequence exhausted."))?;
        Ok(id)
    }
}

/// Snapshot of local attachment and display parameters used to build validated
/// workstation wire requests from a [`WorkIntent`].
#[derive(Clone, Debug)]
pub struct DispatchContext<'a> {
    pub work: &'a WorkHostState,
    /// Opaque attachment token from the live `AttachmentTicket`, if attached.
    pub attachment_token: Option<&'a str>,
    /// Generation bound to the live `AttachmentTicket`, if attached.
    pub attachment_generation: Option<u64>,
    /// Active presentation identifier for app window transfers.
    pub presentation_id: u64,
    /// Client panel geometry for `DisplaysOperation::MatchClient`.
    pub client_display: ClientDisplay,
}

/// One validated host native API request ready for a background worker lane.
#[derive(Clone, Debug)]
pub enum WorkApiRequest {
    RefreshStatus,
    Session(SessionRequest),
    Viewers(ViewersRequest),
    Displays(DisplaysRequest),
    /// `match_client` without anybody's click, as the PC asks for with `match_screen`.
    MatchScreen(DisplaysRequest),
    Apps(AppsRequest),
    Manage(ManageRequest),
    Files(FilesRequest),
    Browser(BrowserRequest),
}

/// One local runtime or UI preference action handled without a host POST.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkLocalAction {
    Browser(BrowserAction),
    SwitchPresentation(PresentationMode),
    ConfirmDesktopSwitch {
        target: PresentationMode,
        expected_generation: u64,
        expected_revision: u64,
        viewer_visit_ids: Vec<u64>,
        reauthorize_viewers: bool,
    },
    SelectActiveDisplay {
        display_id: u64,
    },
    ReleaseInput,
    RestoreWorkspace {
        key: String,
    },
    TogglePinApp {
        app_id: u64,
        pinned: bool,
    },
    CreateAppShortcut {
        app_id: u64,
    },
    ApplySavedLayout {
        layout_id: String,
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
    BrowseSharedFolder {
        folder_id: String,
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
    SetQualityMode(WorkQualityMode),
    SetBatterySaver(bool),
    SetResourceProfile(WorkResourceProfile),
    ApplyCustomResourceCaps(CustomResourceCaps),
    RunConnectionDiagnostics,
    OpenWorkTab(WorkTab),
}

/// Result of translating a [`WorkIntent`] on the UI thread.
#[derive(Clone, Debug)]
pub enum DispatchedWorkAction {
    Api(WorkApiRequest),
    Local(WorkLocalAction),
    /// Truthful local refusal when a precondition (grant, attachment token, bounds)
    /// is missing; never falls back to GameStream or ordinary Desktop.
    RefusedLocally(String),
}

fn require_attachment<'a>(ctx: &DispatchContext<'a>) -> Result<(&'a str, u64), String> {
    let Some(token) = ctx.attachment_token.filter(|t| !t.is_empty()) else {
        return Err(en("Attach to the workstation before performing this action.").to_owned());
    };
    let generation = ctx
        .attachment_generation
        .unwrap_or(ctx.work.generation)
        .max(1);
    Ok((token, generation))
}

fn require_control(ctx: &DispatchContext<'_>) -> Result<(), String> {
    if ctx.work.grants.can_control() {
        Ok(())
    } else {
        Err(en("This device may not control workstations on this PC.").to_owned())
    }
}

fn require_peripheral(ctx: &DispatchContext<'_>, class: PeripheralClass) -> Result<(), String> {
    if ctx.work.grants.has_peripheral(class) {
        Ok(())
    } else {
        Err(trf(
            "{} forwarding is not granted for this device on this PC.",
            &[&tr(class.label())],
        ))
    }
}

/// Translates one [`WorkIntent`] into a validated [`WorkApiRequest`], local action,
/// or truthful local refusal.
pub fn translate_intent(
    ids: &mut RequestIdGenerator,
    ctx: &DispatchContext<'_>,
    intent: WorkIntent,
) -> DispatchedWorkAction {
    match intent {
        WorkIntent::RefreshStatus => DispatchedWorkAction::Api(WorkApiRequest::RefreshStatus),

        // Session lifecycle (create attachment: attachment token intentionally empty)
        WorkIntent::Start => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            build_session_request(
                ids,
                String::new(),
                ctx.work.generation.max(1),
                ctx.work.generation,
                ctx.work.revision,
                SessionAction::Start {},
            )
        }
        WorkIntent::Resume => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            build_session_request(
                ids,
                String::new(),
                ctx.work.generation.max(1),
                ctx.work.generation,
                ctx.work.revision,
                SessionAction::Resume {},
            )
        }
        WorkIntent::Watch => {
            if !ctx.work.grants.can_watch() {
                return DispatchedWorkAction::RefusedLocally(
                    en("This device may not view workstations on this PC.").to_owned(),
                );
            }
            build_session_request(
                ids,
                String::new(),
                ctx.work.generation.max(1),
                ctx.work.generation,
                ctx.work.revision,
                SessionAction::Watch {},
            )
        }

        // Continue here: an unaffiliated authorized controller needs no
        // attachment, while an attached controller keeps the old caller-release
        // form with its exact live attachment token.
        WorkIntent::Handoff => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            let (token, generation) = match ctx.attachment_token.filter(|t| !t.is_empty()) {
                Some(token) => (
                    token.to_owned(),
                    ctx.attachment_generation
                        .unwrap_or(ctx.work.generation)
                        .max(1),
                ),
                None => (String::new(), ctx.work.generation.max(1)),
            };
            build_session_request(
                ids,
                token,
                generation,
                ctx.work.generation,
                ctx.work.revision,
                SessionAction::Handoff {},
            )
        }
        WorkIntent::Disconnect => {
            let (token, generation) = match require_attachment(ctx) {
                Ok(pair) => pair,
                Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
            };
            build_session_request(
                ids,
                token.to_owned(),
                generation,
                ctx.work.generation,
                ctx.work.revision,
                SessionAction::Disconnect {},
            )
        }
        WorkIntent::RestartConfirmed {
            expected_generation,
            expected_revision,
        } => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            let (token, generation) = match require_attachment(ctx) {
                Ok(pair) => pair,
                Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
            };
            build_session_request(
                ids,
                token.to_owned(),
                generation,
                expected_generation,
                expected_revision,
                SessionAction::Restart {
                    confirm_restart: true,
                },
            )
        }
        WorkIntent::EndConfirmed {
            expected_generation,
            expected_revision,
        } => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            let (token, generation) = match require_attachment(ctx) {
                Ok(pair) => pair,
                Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
            };
            build_session_request(
                ids,
                token.to_owned(),
                generation,
                expected_generation,
                expected_revision,
                SessionAction::End { confirm_end: true },
            )
        }

        // Viewers
        WorkIntent::Browser(action) => {
            if let Err(message) = require_control(ctx).and_then(|_| require_attachment(ctx)) {
                return DispatchedWorkAction::RefusedLocally(message);
            }
            DispatchedWorkAction::Local(WorkLocalAction::Browser(action))
        }
        WorkIntent::RefreshViewers
        | WorkIntent::InviteViewer { .. }
        | WorkIntent::RemoveViewer { .. } => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            let (token, generation) = match require_attachment(ctx) {
                Ok(pair) => pair,
                Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
            };
            if ctx.work.phase != WorkSessionPhase::Active
                || !ctx.work.self_is_controller()
                || ctx.attachment_generation != Some(ctx.work.generation)
            {
                return DispatchedWorkAction::RefusedLocally(
                    en("Attach to the workstation before performing this action.").to_owned(),
                );
            }
            let operation = match intent {
                WorkIntent::InviteViewer { device } => {
                    let device = device.trim().to_owned();
                    let eligible = match &ctx.work.viewer_choices {
                        ViewerChoices::Unloaded => false,
                        ViewerChoices::Manual => true,
                        ViewerChoices::Devices(choices) => {
                            choices.iter().any(|c| c.device == device)
                        }
                    };
                    if !eligible {
                        return DispatchedWorkAction::RefusedLocally(
                            en("No paired devices are available to invite.").to_owned(),
                        );
                    }
                    ViewersOperation::Invite { device }
                }
                WorkIntent::RemoveViewer { visit_id } => {
                    ViewersOperation::Remove { viewer: visit_id }
                }
                _ => ViewersOperation::List {},
            };
            let request_id = match ids.next_id() {
                Ok(id) => id,
                Err(msg) => return DispatchedWorkAction::RefusedLocally(msg.to_owned()),
            };
            let req = ViewersRequest {
                attachment: token.to_owned(),
                generation,
                request_id,
                operation,
            };
            match req.validate() {
                Ok(()) => DispatchedWorkAction::Api(WorkApiRequest::Viewers(req)),
                Err(msg) => DispatchedWorkAction::RefusedLocally(msg.to_owned()),
            }
        }

        // Applications & task manager / terminal
        WorkIntent::LaunchApp { app_id } => {
            build_apps_request(ids, ctx, AppsOperation::Launch { app_id })
        }
        WorkIntent::TransferApp {
            app_id,
            close_original_after_verify,
        } => {
            if close_original_after_verify {
                return DispatchedWorkAction::RefusedLocally(
                    en("Closing the original window on the physical PC automatically is not supported by this host yet.")
                        .to_owned(),
                );
            }
            build_apps_request(
                ids,
                ctx,
                AppsOperation::Transfer {
                    app_id,
                    presentation: ctx.presentation_id.max(1),
                },
            )
        }
        WorkIntent::CloseAppWindow { app_id } => {
            build_apps_request(ids, ctx, AppsOperation::CloseWindow { app_id })
        }
        WorkIntent::TerminateProcess {
            pid,
            created_unix_ms,
        } => build_manage_request(
            ids,
            ctx,
            ManageOperation::TerminateProcess {
                pid,
                created_unix_ms,
            },
        ),
        WorkIntent::OpenTerminal => {
            if !ctx.work.grants.can_open_terminal() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Integrated terminal access is not granted for this device.").to_owned(),
                );
            }
            build_manage_request(ids, ctx, ManageOperation::OpenTerminal {})
        }

        // Displays
        WorkIntent::MatchClientMonitors => {
            let mut preferred = ctx.client_display;
            preferred.width = preferred.width.clamp(200, 8192) & !1;
            preferred.height = preferred.height.clamp(200, 8192);
            if !ctx.work.capabilities.multi_display {
                // Decision 1A single-panel RDP resize requires SDR (`!preferred.hdr`).
                preferred.hdr = false;
            }
            build_displays_request(ids, ctx, DisplaysOperation::MatchClient { preferred })
        }
        WorkIntent::ApplyDisplays {
            expected_revision,
            displays,
        } => {
            if !ctx.work.capabilities.multi_display {
                let [single] = displays.as_slice() else {
                    return DispatchedWorkAction::RefusedLocally(
                        en("This host supports a single primary virtual display at origin (0, 0).")
                            .to_owned(),
                    );
                };
                if let Some(current) = ctx.work.displays.first()
                    && single.id != current.id
                {
                    return DispatchedWorkAction::RefusedLocally(
                        en("Display ID does not match the active host virtual display.").to_owned(),
                    );
                }
                if !single.primary
                    || single.x != 0
                    || single.y != 0
                    || !(200..=8192).contains(&single.width)
                    || !(200..=8192).contains(&single.height)
                    || !single.width.is_multiple_of(2)
                    || !(100..=500).contains(&single.scale_pct)
                    || !single
                        .orientation
                        .matches_dimensions(single.width, single.height)
                {
                    return DispatchedWorkAction::RefusedLocally(
                        en("Display settings must keep one primary panel at (0, 0) with even width (200–8192), matching orientation, and 100–500% scale.")
                            .to_owned(),
                    );
                }
            }
            let wire_displays = displays.iter().map(entry_to_workspace_display).collect();
            build_displays_request(
                ids,
                ctx,
                DisplaysOperation::Apply {
                    expected_revision,
                    displays: wire_displays,
                },
            )
        }

        // Peripherals (grant-gated per class)
        WorkIntent::TogglePeripheral {
            peripheral_id,
            class,
            attach,
        } => {
            if let Err(msg) = require_peripheral(ctx, class) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            let op = if attach {
                ManageOperation::AttachPeripheral {
                    peripheral: peripheral_id,
                }
            } else {
                ManageOperation::DetachPeripheral {
                    peripheral: peripheral_id,
                }
            };
            build_manage_request(ids, ctx, op)
        }

        // Local runtime & UI state intents
        WorkIntent::SwitchPresentation(mode) => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            match mode {
                PresentationMode::Desktop | PresentationMode::SingleMonitor { .. } => {
                    if !ctx.work.capabilities.desktop_presentation {
                        return DispatchedWorkAction::RefusedLocally(
                            en("Full Desktop presentation is not advertised by this host.")
                                .to_owned(),
                        );
                    }
                }
                PresentationMode::AppWindows => {
                    if !ctx.work.capabilities.multi_app {
                        return DispatchedWorkAction::RefusedLocally(
                            en("Multi-app window presentation is not advertised by this host.")
                                .to_owned(),
                        );
                    }
                }
            }
            DispatchedWorkAction::Local(WorkLocalAction::SwitchPresentation(mode))
        }
        WorkIntent::ConfirmDesktopSwitch {
            target,
            expected_generation,
            expected_revision,
            viewer_visit_ids,
            reauthorize_viewers,
        } => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            if !ctx.work.capabilities.desktop_presentation {
                return DispatchedWorkAction::RefusedLocally(
                    en("Full Desktop presentation is not advertised by this host.").to_owned(),
                );
            }
            if !matches!(
                target,
                PresentationMode::Desktop | PresentationMode::SingleMonitor { .. }
            ) {
                return DispatchedWorkAction::RefusedLocally(
                    en("Desktop switch confirmation requires a Desktop or single-monitor target.")
                        .to_owned(),
                );
            }
            if reauthorize_viewers {
                if viewer_visit_ids.is_empty() {
                    return DispatchedWorkAction::RefusedLocally(
                        en("Reauthorizing viewers requires at least one nonzero viewer visit ID.")
                            .to_owned(),
                    );
                }
                if viewer_visit_ids.len() > MAX_REAUTHORIZE_VIEWERS {
                    return DispatchedWorkAction::RefusedLocally(
                        en("Too many viewer visit IDs to reauthorize in one presentation switch.")
                            .to_owned(),
                    );
                }
                let mut seen = std::collections::BTreeSet::new();
                for &vid in &viewer_visit_ids {
                    if vid == 0 || !seen.insert(vid) {
                        return DispatchedWorkAction::RefusedLocally(
                            en("Reauthorized viewer visit IDs must be unique and nonzero.")
                                .to_owned(),
                        );
                    }
                }
            }
            DispatchedWorkAction::Local(WorkLocalAction::ConfirmDesktopSwitch {
                target,
                expected_generation,
                expected_revision,
                viewer_visit_ids,
                reauthorize_viewers,
            })
        }
        WorkIntent::SelectActiveDisplay { display_id } => {
            if let Err(msg) = require_control(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            if !ctx.work.capabilities.desktop_presentation {
                return DispatchedWorkAction::RefusedLocally(
                    en("Full Desktop presentation is not advertised by this host.").to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::SelectActiveDisplay { display_id })
        }
        WorkIntent::ReleaseInput => DispatchedWorkAction::Local(WorkLocalAction::ReleaseInput),
        WorkIntent::RestoreWorkspace { key } => {
            DispatchedWorkAction::Local(WorkLocalAction::RestoreWorkspace { key })
        }
        WorkIntent::TogglePinApp { app_id, pinned } => {
            DispatchedWorkAction::Local(WorkLocalAction::TogglePinApp { app_id, pinned })
        }
        WorkIntent::CreateAppShortcut { app_id } => {
            if !ctx.work.capabilities.app_shortcuts {
                return DispatchedWorkAction::RefusedLocally(
                    en("Desktop shortcuts for workstation apps are not supported by this host yet.")
                        .to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::CreateAppShortcut { app_id })
        }
        WorkIntent::ApplySavedLayout { layout_id } => {
            if !ctx.work.capabilities.saved_layouts {
                return DispatchedWorkAction::RefusedLocally(
                    en("Saved display layouts are not supported by this host yet.").to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::ApplySavedLayout { layout_id })
        }
        WorkIntent::SetPeripheralRemembered {
            peripheral_id,
            remembered,
        } => DispatchedWorkAction::Local(WorkLocalAction::SetPeripheralRemembered {
            peripheral_id,
            remembered,
        }),
        WorkIntent::SetClipboardRead(enabled) => {
            DispatchedWorkAction::Local(WorkLocalAction::SetClipboardRead(enabled))
        }
        WorkIntent::SetClipboardWrite(enabled) => {
            DispatchedWorkAction::Local(WorkLocalAction::SetClipboardWrite(enabled))
        }
        WorkIntent::SetNotifications(enabled) => {
            DispatchedWorkAction::Local(WorkLocalAction::SetNotifications(enabled))
        }
        WorkIntent::SetRememberIdentitiesOptIn(enabled) => {
            DispatchedWorkAction::Local(WorkLocalAction::SetRememberIdentitiesOptIn(enabled))
        }
        WorkIntent::ToggleMicrophoneMute => {
            DispatchedWorkAction::Local(WorkLocalAction::ToggleMicrophoneMute)
        }
        WorkIntent::RefreshSharedFolders => {
            if !ctx.work.grants.can_files_read() && !ctx.work.grants.can_files_write() {
                return DispatchedWorkAction::RefusedLocally(
                    en("File sharing requires “Read files” or “Write files” on this PC.")
                        .to_owned(),
                );
            }
            build_files_request(ids, ctx, FilesOperation::ListShares {})
        }
        WorkIntent::BrowseSharedFolder { folder_id } => {
            DispatchedWorkAction::Local(WorkLocalAction::BrowseSharedFolder { folder_id })
        }
        WorkIntent::BrowseDirectory {
            share_id,
            parent_entry,
            cursor,
        } => {
            if !ctx.work.grants.can_files_read() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Browsing shared folders requires “Read files” on this PC.").to_owned(),
                );
            }
            build_files_request(
                ids,
                ctx,
                FilesOperation::ListDirectory {
                    share: share_id,
                    parent_entry,
                    cursor,
                },
            )
        }
        WorkIntent::DownloadSharedFile {
            share_id,
            entry_id,
            name,
        } => {
            if !ctx.work.grants.can_files_read() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Downloading files requires “Read files” on this PC.").to_owned(),
                );
            }
            if !ctx.work.capabilities.files_download {
                return DispatchedWorkAction::RefusedLocally(
                    en("This PC does not advertise workstation file downloads.").to_owned(),
                );
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            DispatchedWorkAction::Local(WorkLocalAction::DownloadSharedFile {
                share_id,
                entry_id,
                name,
            })
        }
        WorkIntent::UploadFilesToShare {
            share_id,
            parent_entry,
        } => {
            if !ctx.work.grants.can_files_write() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Uploading files requires “Write files” on this PC.").to_owned(),
                );
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            DispatchedWorkAction::Local(WorkLocalAction::UploadFilesToShare {
                share_id,
                parent_entry,
            })
        }
        WorkIntent::UploadClipboardFile => {
            if !nightjar_desktop_ui::device::HAS_FILES {
                return DispatchedWorkAction::RefusedLocally(
                    en("This device cannot send files via the clipboard.").to_owned(),
                );
            }
            if !ctx.work.grants.can_clipboard_write() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Requires “Write clipboard” on the PC.").to_owned(),
                );
            }
            if !ctx.work.grants.can_files_write() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Uploading files requires “Write files” on this PC.").to_owned(),
                );
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            DispatchedWorkAction::Local(WorkLocalAction::UploadClipboardFile)
        }
        WorkIntent::ToggleDriveMount { mount_id, mount } => {
            if !ctx.work.capabilities.drive_mounts {
                return DispatchedWorkAction::RefusedLocally(
                    en("OS drive mounts are not supported by this host yet. Use the Files browser to upload or download.")
                        .to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::ToggleDriveMount { mount_id, mount })
        }
        WorkIntent::AcceptFileOffer { offer_id } => {
            if !ctx.work.grants.can_clipboard_read() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Requires “Read clipboard” on the PC.").to_owned(),
                );
            }
            if !ctx.work.grants.can_files_read() {
                return DispatchedWorkAction::RefusedLocally(
                    en("Downloading files requires “Read files” on this PC.").to_owned(),
                );
            }
            if let Err(msg) = require_attachment(ctx) {
                return DispatchedWorkAction::RefusedLocally(msg);
            }
            DispatchedWorkAction::Local(WorkLocalAction::AcceptFileOffer { offer_id })
        }
        WorkIntent::DeclineFileOffer { offer_id } => {
            DispatchedWorkAction::Local(WorkLocalAction::DeclineFileOffer { offer_id })
        }
        WorkIntent::PauseTransfer { transfer_id } => {
            DispatchedWorkAction::Local(WorkLocalAction::PauseTransfer { transfer_id })
        }
        WorkIntent::ResumeTransfer { transfer_id } => {
            let Some(transfer) = ctx
                .work
                .transfers
                .iter()
                .find(|transfer| transfer.transfer_id == transfer_id)
            else {
                return DispatchedWorkAction::RefusedLocally(en("Transfer not found.").to_owned());
            };
            let refusal = match (transfer.origin, transfer.direction) {
                (TransferOrigin::Clipboard, TransferDirection::Download) => {
                    if !(ctx.work.grants.can_clipboard_read() && ctx.work.grants.can_files_read()) {
                        Some(en(
                            "To receive clipboard files, connect with “Read clipboard” and “Read files” turned on.",
                        ))
                    } else {
                        None
                    }
                }
                (TransferOrigin::Clipboard, TransferDirection::Upload) => {
                    if !(ctx.work.grants.can_clipboard_write() && ctx.work.grants.can_files_write())
                    {
                        Some(en(
                            "To send clipboard files, connect with “Write clipboard” and “Write files” turned on.",
                        ))
                    } else {
                        None
                    }
                }
                (TransferOrigin::Direct, TransferDirection::Download) => {
                    if !ctx.work.grants.can_files_read() {
                        Some(en("“Read files” is required to resume downloads."))
                    } else {
                        None
                    }
                }
                (TransferOrigin::Direct, TransferDirection::Upload) => {
                    if !ctx.work.grants.can_files_write() {
                        Some(en("“Write files” is required to resume uploads."))
                    } else {
                        None
                    }
                }
            };
            if let Some(msg) = refusal {
                return DispatchedWorkAction::RefusedLocally(msg.to_owned());
            }
            DispatchedWorkAction::Local(WorkLocalAction::ResumeTransfer { transfer_id })
        }
        WorkIntent::CancelTransfer { transfer_id } => {
            DispatchedWorkAction::Local(WorkLocalAction::CancelTransfer { transfer_id })
        }
        WorkIntent::SetQualityMode(mode) => {
            if !ctx.work.capabilities.host_quality_controls {
                return DispatchedWorkAction::RefusedLocally(
                    en("Host workstation quality controls are not supported by this host yet.")
                        .to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::SetQualityMode(mode))
        }
        WorkIntent::SetBatterySaver(enabled) => {
            if !ctx.work.capabilities.host_quality_controls {
                return DispatchedWorkAction::RefusedLocally(
                    en("Host workstation battery saver is not supported by this host yet.")
                        .to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::SetBatterySaver(enabled))
        }
        WorkIntent::SetResourceProfile(profile) => {
            if !ctx.work.capabilities.host_resource_controls {
                return DispatchedWorkAction::RefusedLocally(
                    en("Host workstation resource profiles are not supported by this host yet.")
                        .to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::SetResourceProfile(profile))
        }
        WorkIntent::ApplyCustomResourceCaps(caps) => {
            if !ctx.work.capabilities.host_resource_controls {
                return DispatchedWorkAction::RefusedLocally(
                    en("Host workstation resource caps are not supported by this host yet.")
                        .to_owned(),
                );
            }
            DispatchedWorkAction::Local(WorkLocalAction::ApplyCustomResourceCaps(caps))
        }
        WorkIntent::RunConnectionDiagnostics => {
            DispatchedWorkAction::Local(WorkLocalAction::RunConnectionDiagnostics)
        }
        WorkIntent::OpenWorkTab(tab) => {
            DispatchedWorkAction::Local(WorkLocalAction::OpenWorkTab(tab))
        }
    }
}

fn build_session_request(
    ids: &mut RequestIdGenerator,
    attachment: String,
    generation: u64,
    expected_generation: u64,
    expected_revision: u64,
    action: SessionAction,
) -> DispatchedWorkAction {
    let request_id = match ids.next_id() {
        Ok(id) => id,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    };
    let req = SessionRequest {
        attachment,
        generation,
        request_id,
        expected_generation,
        expected_revision,
        action,
    };
    match req.validate() {
        Ok(()) => DispatchedWorkAction::Api(WorkApiRequest::Session(req)),
        Err(msg) => DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    }
}

fn build_apps_request(
    ids: &mut RequestIdGenerator,
    ctx: &DispatchContext<'_>,
    operation: AppsOperation,
) -> DispatchedWorkAction {
    if let Err(msg) = require_control(ctx) {
        return DispatchedWorkAction::RefusedLocally(msg);
    }
    let (token, generation) = match require_attachment(ctx) {
        Ok(pair) => pair,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
    };
    let request_id = match ids.next_id() {
        Ok(id) => id,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    };
    let req = AppsRequest {
        attachment: token.to_owned(),
        generation,
        request_id,
        operation,
    };
    match req.validate() {
        Ok(()) => DispatchedWorkAction::Api(WorkApiRequest::Apps(req)),
        Err(msg) => DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    }
}

fn build_displays_request(
    ids: &mut RequestIdGenerator,
    ctx: &DispatchContext<'_>,
    operation: DisplaysOperation,
) -> DispatchedWorkAction {
    if let Err(msg) = require_control(ctx) {
        return DispatchedWorkAction::RefusedLocally(msg);
    }
    let (token, generation) = match require_attachment(ctx) {
        Ok(pair) => pair,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
    };
    let request_id = match ids.next_id() {
        Ok(id) => id,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    };
    let req = DisplaysRequest {
        attachment: token.to_owned(),
        generation,
        request_id,
        operation,
    };
    match req.validate() {
        Ok(()) => DispatchedWorkAction::Api(WorkApiRequest::Displays(req)),
        Err(msg) => DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    }
}

fn build_manage_request(
    ids: &mut RequestIdGenerator,
    ctx: &DispatchContext<'_>,
    operation: ManageOperation,
) -> DispatchedWorkAction {
    if let Err(msg) = require_control(ctx) {
        return DispatchedWorkAction::RefusedLocally(msg);
    }
    let (token, generation) = match require_attachment(ctx) {
        Ok(pair) => pair,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
    };
    let request_id = match ids.next_id() {
        Ok(id) => id,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    };
    let req = ManageRequest {
        attachment: token.to_owned(),
        generation,
        request_id,
        operation,
    };
    match req.validate() {
        Ok(()) => DispatchedWorkAction::Api(WorkApiRequest::Manage(req)),
        Err(msg) => DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    }
}

fn build_files_request(
    ids: &mut RequestIdGenerator,
    ctx: &DispatchContext<'_>,
    operation: FilesOperation,
) -> DispatchedWorkAction {
    if let Err(msg) = require_control(ctx) {
        return DispatchedWorkAction::RefusedLocally(msg);
    }
    let (token, generation) = match require_attachment(ctx) {
        Ok(pair) => pair,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg),
    };
    let request_id = match ids.next_id() {
        Ok(id) => id,
        Err(msg) => return DispatchedWorkAction::RefusedLocally(msg.to_owned()),
    };
    let req = FilesRequest {
        attachment: token.to_owned(),
        generation,
        request_id,
        operation,
    };
    match req.validate() {
        Ok(()) => DispatchedWorkAction::Api(WorkApiRequest::Files(req)),
        Err(_) => {
            DispatchedWorkAction::RefusedLocally(en("Could not prepare the files request.").into())
        }
    }
}

/// Builds a validated `FilesRequest` (`ListShares`, `ListDirectory`, or `Stat`) directly
/// for a live controller attachment.
pub fn build_validated_files_request(
    ids: &mut RequestIdGenerator,
    token: &str,
    generation: u64,
    operation: FilesOperation,
) -> Result<FilesRequest, String> {
    let request_id = ids.next_id().map_err(str::to_owned)?;
    let req = FilesRequest {
        attachment: token.to_owned(),
        generation: generation.max(1),
        request_id,
        operation,
    };
    req.validate()
        .map_err(|_| en("Could not prepare the files request.").to_owned())?;
    Ok(req)
}

/// Helper to build initial post-attach poll requests (displays, apps, viewers, manage).
pub fn build_post_attach_fetches(
    ids: &mut RequestIdGenerator,
    token: &str,
    generation: u64,
    can_control: bool,
) -> Vec<WorkApiRequest> {
    let mut out = Vec::new();
    let generation = generation.max(1);
    if let Ok(req_id) = ids.next_id() {
        let req = DisplaysRequest {
            attachment: token.to_owned(),
            generation,
            request_id: req_id,
            operation: DisplaysOperation::Get {},
        };
        if req.validate().is_ok() {
            out.push(WorkApiRequest::Displays(req));
        }
    }
    if let Ok(req_id) = ids.next_id() {
        let req = AppsRequest {
            attachment: token.to_owned(),
            generation,
            request_id: req_id,
            operation: AppsOperation::List {},
        };
        if req.validate().is_ok() {
            out.push(WorkApiRequest::Apps(req));
        }
    }
    if let Ok(req_id) = ids.next_id() {
        let req = ViewersRequest {
            attachment: token.to_owned(),
            generation,
            request_id: req_id,
            operation: ViewersOperation::List {},
        };
        if req.validate().is_ok() {
            out.push(WorkApiRequest::Viewers(req));
        }
    }
    if can_control && let Ok(req_id) = ids.next_id() {
        let req = ManageRequest {
            attachment: token.to_owned(),
            generation,
            request_id: req_id,
            operation: ManageOperation::ListProcesses {},
        };
        if req.validate().is_ok() {
            out.push(WorkApiRequest::Manage(req));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_ui::ui::work::{DisplayOrientation, WorkDisplayEntry, WorkGrants};

    fn control_state() -> WorkHostState {
        let mut work = WorkHostState {
            generation: 9,
            revision: 14,
            grants: WorkGrants {
                view: true,
                control: true,
                terminal: false,
                ..WorkGrants::default()
            },
            ..WorkHostState::default()
        };
        work.grants.peripherals.insert(PeripheralClass::Microphone);
        work
    }

    fn client_display() -> ClientDisplay {
        ClientDisplay {
            width: 2560,
            height: 1440,
            refresh_millihz: 120_000,
            hdr: false,
        }
    }

    #[test]
    fn viewer_picker_checks_the_exact_controller_generation_and_current_handle() {
        use nightjar_core::http::native_api::workstation::ViewerInvitee;
        use nightjar_desktop_ui::ui::work::{WorkMember, WorkRole};

        let mut work = control_state();
        work.phase = WorkSessionPhase::Active;
        work.controller = Some(WorkMember {
            visit_id: 0,
            device: "Laptop".into(),
            role: WorkRole::Control,
            is_self: true,
            since_label: String::new(),
        });
        work.viewer_choices = ViewerChoices::Devices(vec![ViewerInvitee {
            name: "Tablet".into(),
            device: "selected".into(),
            invited: false,
        }]);
        let mut ids = RequestIdGenerator::new();
        let mut send = |work: &WorkHostState, generation: u64, intent| {
            translate_intent(
                &mut ids,
                &DispatchContext {
                    work,
                    attachment_token: Some("current"),
                    attachment_generation: Some(generation),
                    presentation_id: 1,
                    client_display: client_display(),
                },
                intent,
            )
        };
        let invite = |device: &str| WorkIntent::InviteViewer {
            device: device.into(),
        };
        assert!(matches!(
            send(&work, 9, WorkIntent::RefreshViewers),
            DispatchedWorkAction::Api(WorkApiRequest::Viewers(ViewersRequest {
                operation: ViewersOperation::List {},
                ..
            }))
        ));
        for (generation, key) in [(8, "selected"), (9, "expired"), (9, "Tablet")] {
            assert!(matches!(
                send(&work, generation, invite(key)),
                DispatchedWorkAction::RefusedLocally(_)
            ));
        }
        assert!(matches!(send(&work, 9, invite("selected")),
            DispatchedWorkAction::Api(WorkApiRequest::Viewers(ViewersRequest {
                operation: ViewersOperation::Invite { device }, .. })) if device == "selected"));
        work.controller.as_mut().unwrap().is_self = false;
        assert!(matches!(
            send(&work, 9, invite("selected")),
            DispatchedWorkAction::RefusedLocally(_)
        ));
    }

    #[test]
    fn session_intents_assign_monotonic_request_ids_and_explicit_confirm_flags() {
        let work = control_state();
        let mut ids = RequestIdGenerator::new();
        let ctx = DispatchContext {
            work: &work,
            attachment_token: Some("tok-live-1"),
            attachment_generation: Some(9),
            presentation_id: 2,
            client_display: client_display(),
        };

        let DispatchedWorkAction::Api(WorkApiRequest::Session(start)) =
            translate_intent(&mut ids, &ctx, WorkIntent::Start)
        else {
            panic!("expected start session request");
        };
        assert_eq!(start.request_id, 1);
        assert!(start.attachment.is_empty());
        assert_eq!(start.expected_generation, 9);
        assert_eq!(start.expected_revision, 14);
        assert_eq!(start.action, SessionAction::Start {});

        let DispatchedWorkAction::Api(WorkApiRequest::Session(restart)) = translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::RestartConfirmed {
                expected_generation: 9,
                expected_revision: 14,
            },
        ) else {
            panic!("expected restart request");
        };
        assert_eq!(restart.request_id, 2);
        assert_eq!(restart.attachment, "tok-live-1");
        assert_eq!(
            restart.action,
            SessionAction::Restart {
                confirm_restart: true
            }
        );

        let DispatchedWorkAction::Api(WorkApiRequest::Session(end)) = translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::EndConfirmed {
                expected_generation: 9,
                expected_revision: 14,
            },
        ) else {
            panic!("expected end request");
        };
        assert_eq!(end.request_id, 3);
        assert_eq!(end.expected_generation, 9);
        assert_eq!(end.expected_revision, 14);
        assert_eq!(end.action, SessionAction::End { confirm_end: true });
    }

    #[test]
    fn continue_here_handoff_omits_attachment_for_unaffiliated_and_keeps_it_for_release() {
        let work = control_state();
        let mut ids = RequestIdGenerator::new();
        let unaffiliated = DispatchContext {
            work: &work,
            attachment_token: None,
            attachment_generation: None,
            presentation_id: 1,
            client_display: client_display(),
        };
        let DispatchedWorkAction::Api(WorkApiRequest::Session(handoff)) =
            translate_intent(&mut ids, &unaffiliated, WorkIntent::Handoff)
        else {
            panic!("expected handoff session request");
        };
        assert!(handoff.validate().is_ok());
        assert!(handoff.attachment.is_empty());
        assert_eq!(handoff.generation, 9);
        assert_eq!(handoff.expected_generation, 9);
        assert_eq!(handoff.expected_revision, 14);
        assert_eq!(handoff.action, SessionAction::Handoff {});

        let attached = DispatchContext {
            work: &work,
            attachment_token: Some("tok-live-1"),
            attachment_generation: Some(9),
            ..unaffiliated
        };
        let DispatchedWorkAction::Api(WorkApiRequest::Session(release)) =
            translate_intent(&mut ids, &attached, WorkIntent::Handoff)
        else {
            panic!("expected caller-release handoff request");
        };
        assert_eq!(release.attachment, "tok-live-1");
        assert_eq!(release.generation, 9);
        assert_eq!(release.action, SessionAction::Handoff {});
        assert_eq!(release.request_id, 2);

        let mut ungranted = work.clone();
        ungranted.grants.control = false;
        let no_control = DispatchContext {
            work: &ungranted,
            ..unaffiliated
        };
        assert!(matches!(
            translate_intent(&mut ids, &no_control, WorkIntent::Handoff),
            DispatchedWorkAction::RefusedLocally(_)
        ));
    }

    #[test]
    fn unattached_or_ungranted_intents_refuse_locally_without_fallback() {
        let work = control_state();
        let mut ids = RequestIdGenerator::new();
        let unattached = DispatchContext {
            work: &work,
            attachment_token: None,
            attachment_generation: None,
            presentation_id: 1,
            client_display: client_display(),
        };

        assert!(matches!(
            translate_intent(&mut ids, &unattached, WorkIntent::Disconnect),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &unattached,
                WorkIntent::EndConfirmed {
                    expected_generation: 9,
                    expected_revision: 14
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));

        let attached = DispatchContext {
            attachment_token: Some("tok-live-1"),
            attachment_generation: Some(9),
            ..unattached
        };
        // Terminal grant is false -> refused locally.
        assert!(matches!(
            translate_intent(&mut ids, &attached, WorkIntent::OpenTerminal),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        // Webcam peripheral is not granted -> refused locally; Microphone is granted -> Api.
        assert!(matches!(
            translate_intent(
                &mut ids,
                &attached,
                WorkIntent::TogglePeripheral {
                    peripheral_id: 5,
                    class: PeripheralClass::Webcam,
                    attach: true
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &attached,
                WorkIntent::TogglePeripheral {
                    peripheral_id: 5,
                    class: PeripheralClass::Microphone,
                    attach: true
                }
            ),
            DispatchedWorkAction::Api(WorkApiRequest::Manage(_))
        ));
    }

    #[test]
    fn apply_displays_maps_entries_and_validates_bounds() {
        let work = control_state();
        let mut ids = RequestIdGenerator::new();
        let ctx = DispatchContext {
            work: &work,
            attachment_token: Some("tok-live-1"),
            attachment_generation: Some(9),
            presentation_id: 1,
            client_display: client_display(),
        };

        // Empty list fails validation cleanly.
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::ApplyDisplays {
                    expected_revision: 14,
                    displays: vec![],
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));

        let entry = WorkDisplayEntry {
            id: 1,
            label: "Primary".into(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            scale_pct: 125,
            orientation: DisplayOrientation::Landscape,
            primary: true,
            refresh_hz: 120,
        };
        let DispatchedWorkAction::Api(WorkApiRequest::Displays(req)) = translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::ApplyDisplays {
                expected_revision: 14,
                displays: vec![entry],
            },
        ) else {
            panic!("expected displays request");
        };
        assert!(req.validate().is_ok());
        assert_eq!(req.generation, 9);

        // Decision 1A single-panel host refuses odd width, non-origin, or landscape dims in Portrait.
        let bad_portrait = WorkDisplayEntry {
            id: 1,
            label: String::new(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_pct: 100,
            orientation: DisplayOrientation::Portrait,
            primary: true,
            refresh_hz: 60,
        };
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::ApplyDisplays {
                    expected_revision: 14,
                    displays: vec![bad_portrait],
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));
    }

    #[test]
    fn capability_and_unbacked_actions_refuse_honestly() {
        let mut work = control_state();
        work.capabilities.desktop_presentation = false;
        work.capabilities.multi_app = false;
        let mut ids = RequestIdGenerator::new();
        let ctx = DispatchContext {
            work: &work,
            attachment_token: Some("tok-live-1"),
            attachment_generation: Some(9),
            presentation_id: 1,
            client_display: client_display(),
        };

        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::SwitchPresentation(PresentationMode::Desktop)
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::SwitchPresentation(PresentationMode::AppWindows)
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::TransferApp {
                    app_id: 1,
                    close_original_after_verify: true,
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(&mut ids, &ctx, WorkIntent::CreateAppShortcut { app_id: 1 }),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::ToggleDriveMount {
                    mount_id: "m1".into(),
                    mount: true
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));

        work.capabilities.desktop_presentation = true;
        let ctx_desktop = DispatchContext {
            work: &work,
            attachment_token: Some("tok-live-1"),
            attachment_generation: Some(9),
            presentation_id: 1,
            client_display: client_display(),
        };
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx_desktop,
                WorkIntent::ConfirmDesktopSwitch {
                    target: PresentationMode::Desktop,
                    expected_generation: 9,
                    expected_revision: 14,
                    viewer_visit_ids: vec![11, 12],
                    reauthorize_viewers: false,
                }
            ),
            DispatchedWorkAction::Local(WorkLocalAction::ConfirmDesktopSwitch { .. })
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx_desktop,
                WorkIntent::ConfirmDesktopSwitch {
                    target: PresentationMode::Desktop,
                    expected_generation: 9,
                    expected_revision: 14,
                    viewer_visit_ids: vec![11, 12],
                    reauthorize_viewers: true,
                }
            ),
            DispatchedWorkAction::Local(WorkLocalAction::ConfirmDesktopSwitch {
                reauthorize_viewers: true,
                ..
            })
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx_desktop,
                WorkIntent::ConfirmDesktopSwitch {
                    target: PresentationMode::Desktop,
                    expected_generation: 9,
                    expected_revision: 14,
                    viewer_visit_ids: vec![0],
                    reauthorize_viewers: true,
                }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));
    }

    #[test]
    fn clipboard_file_upload_and_offer_accept_gate_on_live_grants_and_attachment() {
        let mut work = control_state();
        work.grants.clipboard_write = true;
        work.grants.files_write = true;
        work.grants.clipboard_read = true;
        work.grants.files_read = true;
        let mut ids = RequestIdGenerator::new();
        let attached = DispatchContext {
            work: &work,
            attachment_token: Some("tok_clip"),
            attachment_generation: Some(9),
            presentation_id: 1,
            client_display: client_display(),
        };
        assert!(matches!(
            translate_intent(&mut ids, &attached, WorkIntent::UploadClipboardFile),
            DispatchedWorkAction::Local(WorkLocalAction::UploadClipboardFile)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &attached,
                WorkIntent::AcceptFileOffer { offer_id: 44 }
            ),
            DispatchedWorkAction::Local(WorkLocalAction::AcceptFileOffer { offer_id: 44 })
        ));

        let unattached = DispatchContext {
            attachment_token: None,
            attachment_generation: None,
            ..attached
        };
        assert!(matches!(
            translate_intent(&mut ids, &unattached, WorkIntent::UploadClipboardFile),
            DispatchedWorkAction::RefusedLocally(_)
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &unattached,
                WorkIntent::AcceptFileOffer { offer_id: 44 }
            ),
            DispatchedWorkAction::RefusedLocally(_)
        ));

        let mut no_clipboard_write = work.clone();
        no_clipboard_write.grants.clipboard_write = false;
        let ctx = DispatchContext {
            work: &no_clipboard_write,
            ..attached
        };
        match translate_intent(&mut ids, &ctx, WorkIntent::UploadClipboardFile) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Write clipboard"), "{msg}");
            }
            other => panic!("expected local refusal, got {other:?}"),
        }

        let mut no_files_write = work.clone();
        no_files_write.grants.files_write = false;
        let ctx = DispatchContext {
            work: &no_files_write,
            ..attached
        };
        match translate_intent(&mut ids, &ctx, WorkIntent::UploadClipboardFile) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Write files"), "{msg}");
            }
            other => panic!("expected local refusal, got {other:?}"),
        }

        let mut no_clipboard_read = work.clone();
        no_clipboard_read.grants.clipboard_read = false;
        let ctx = DispatchContext {
            work: &no_clipboard_read,
            ..attached
        };
        match translate_intent(&mut ids, &ctx, WorkIntent::AcceptFileOffer { offer_id: 44 }) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Read clipboard"), "{msg}");
            }
            other => panic!("expected local refusal, got {other:?}"),
        }
    }

    #[test]
    fn clipboard_resume_requires_live_directional_clipboard_and_files_grants() {
        use nightjar_desktop_ui::ui::work::{
            TransferDirection, TransferOrigin, TransferStatus, WorkFileTransfer,
        };

        let mut work = control_state();
        work.grants.clipboard_read = true;
        work.grants.files_read = true;
        work.transfers = vec![
            WorkFileTransfer {
                transfer_id: 1,
                name: "clip-down.bin".into(),
                direction: TransferDirection::Download,
                origin: TransferOrigin::Clipboard,
                bytes_done: 1,
                bytes_total: 2,
                status: TransferStatus::PausedResumable,
                integrity_verified: false,
                requires_fresh_consent: true,
                detail: None,
            },
            WorkFileTransfer {
                transfer_id: 2,
                name: "clip-up.bin".into(),
                direction: TransferDirection::Upload,
                origin: TransferOrigin::Clipboard,
                bytes_done: 1,
                bytes_total: 2,
                status: TransferStatus::PausedResumable,
                integrity_verified: false,
                requires_fresh_consent: true,
                detail: None,
            },
            WorkFileTransfer {
                transfer_id: 3,
                name: "direct-down.bin".into(),
                direction: TransferDirection::Download,
                origin: TransferOrigin::Direct,
                bytes_done: 1,
                bytes_total: 2,
                status: TransferStatus::PausedResumable,
                integrity_verified: false,
                requires_fresh_consent: true,
                detail: None,
            },
        ];
        let mut ids = RequestIdGenerator::new();
        let ctx = DispatchContext {
            work: &work,
            attachment_token: Some("tok_resume"),
            attachment_generation: Some(9),
            presentation_id: 1,
            client_display: client_display(),
        };
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::ResumeTransfer { transfer_id: 1 }
            ),
            DispatchedWorkAction::Local(WorkLocalAction::ResumeTransfer { transfer_id: 1 })
        ));
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::ResumeTransfer { transfer_id: 3 }
            ),
            DispatchedWorkAction::Local(WorkLocalAction::ResumeTransfer { transfer_id: 3 })
        ));
        match translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::ResumeTransfer { transfer_id: 2 },
        ) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Write clipboard"), "{msg}");
                assert!(msg.contains("Write files"), "{msg}");
            }
            other => panic!("expected clipboard upload refusal, got {other:?}"),
        }

        let mut no_clipboard_read = work.clone();
        no_clipboard_read.grants.clipboard_read = false;
        let ctx = DispatchContext {
            work: &no_clipboard_read,
            ..ctx
        };
        match translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::ResumeTransfer { transfer_id: 1 },
        ) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Read clipboard"), "{msg}");
                assert!(msg.contains("Read files"), "{msg}");
            }
            other => panic!("expected clipboard download refusal, got {other:?}"),
        }

        let mut no_files_read = work.clone();
        no_files_read.grants.files_read = false;
        let ctx = DispatchContext {
            work: &no_files_read,
            ..ctx
        };
        match translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::ResumeTransfer { transfer_id: 1 },
        ) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Read clipboard"), "{msg}");
                assert!(msg.contains("Read files"), "{msg}");
            }
            other => panic!("expected clipboard files refusal, got {other:?}"),
        }
        match translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::ResumeTransfer { transfer_id: 3 },
        ) {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert!(msg.contains("Read files"), "{msg}");
            }
            other => panic!("expected direct files refusal, got {other:?}"),
        }

        let mut upload_grants = work.clone();
        upload_grants.grants.clipboard_write = true;
        upload_grants.grants.files_write = true;
        let ctx = DispatchContext {
            work: &upload_grants,
            ..ctx
        };
        assert!(matches!(
            translate_intent(
                &mut ids,
                &ctx,
                WorkIntent::ResumeTransfer { transfer_id: 2 }
            ),
            DispatchedWorkAction::Local(WorkLocalAction::ResumeTransfer { transfer_id: 2 })
        ));
        match translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::ResumeTransfer { transfer_id: 99 },
        ) {
            DispatchedWorkAction::RefusedLocally(msg) => assert_eq!(msg, en("Transfer not found.")),
            other => panic!("expected missing transfer refusal, got {other:?}"),
        }
    }

    #[test]
    fn v1_invalid_files_request_returns_localized_message() {
        let mut work = control_state();
        work.grants.files_read = true;
        let ctx = DispatchContext {
            work: &work,
            attachment_token: Some("tok_files"),
            attachment_generation: Some(1),
            presentation_id: 1,
            client_display: client_display(),
        };
        let mut ids = RequestIdGenerator::new();
        let action = translate_intent(
            &mut ids,
            &ctx,
            WorkIntent::BrowseDirectory {
                share_id: 0,
                parent_entry: None,
                cursor: None,
            },
        );
        match action {
            DispatchedWorkAction::RefusedLocally(msg) => {
                assert_eq!(msg, en("Could not prepare the files request."));
            }
            other => panic!("expected localized RefusedLocally, got {other:?}"),
        }
        let err = build_validated_files_request(
            &mut ids,
            "tok_files",
            1,
            FilesOperation::ListDirectory {
                share: 0,
                parent_entry: None,
                cursor: None,
            },
        )
        .unwrap_err();
        assert_eq!(err, en("Could not prepare the files request."));
    }
}
