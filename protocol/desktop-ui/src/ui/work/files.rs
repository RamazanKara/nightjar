//! Work's Files: files offered through the clipboard, transfers with consent, resume and integrity,
//! the PC's shared folders and what is in them, and this device's drives in the workstation.

use egui::{Id, Ui};

use crate::strings::{en, tr, trf};
use crate::theme::{ERROR, MOON, OK, OUTLINE, WARN, space};
use crate::ui::Icon;
use crate::ui::widgets::{Tone, group_row};

use super::model::{
    TransferDirection, TransferOrigin, TransferStatus, WorkBrowseEntry, WorkDriveMount,
    WorkFileOffer, WorkFileOfferState, WorkFileTransfer, WorkHostState, WorkIntent,
    WorkSessionPhase, WorkSharedFolder,
};
use super::rows::{self, Act, Line};

pub const FILES_REFRESH_SHARES_ID: &str = "work-files-refresh-shares";
pub const FILES_REFRESH_DIR_ID: &str = "work-files-refresh-dir";
pub const FILES_UPLOAD_ID: &str = "work-files-upload";
pub const FILES_CLIPBOARD_UPLOAD_ID: &str = "work-files-clipboard-upload";
pub const FILES_LOAD_MORE_ID: &str = "work-files-load-more";

pub fn show(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::columns(ui, |ui, side| {
        if side == 0 {
            show_offers(ui, work, intents);
            rows::section_gap(ui);
            show_transfers(ui, work, intents);
        } else {
            show_shared_folders(ui, work, intents);
            if let Some(share_id) = work.file_browser.active_share_id {
                rows::section_gap(ui);
                show_folder(ui, work, share_id, intents);
            }
            show_drives(ui, work, intents);
        }
    });
}

fn controls_files(work: &WorkHostState) -> bool {
    work.phase == WorkSessionPhase::Active && work.self_is_controller() && work.grants.can_control()
}

/// Live resume gate shared by clipboard and direct transfers. Clipboard transfers must
/// still hold both the matching directional clipboard grant and the matching files grant.
fn transfer_resume_access(
    work: &WorkHostState,
    transfer: &WorkFileTransfer,
) -> (bool, Option<&'static str>) {
    if !controls_files(work) {
        return (false, None);
    }
    let (allowed, refusal) = match (transfer.origin, transfer.direction) {
        (TransferOrigin::Clipboard, TransferDirection::Upload) => (
            work.grants.can_clipboard_write() && work.grants.can_files_write(),
            en(
                "To send clipboard files, connect with “Write clipboard” and “Write files” turned on.",
            ),
        ),
        (TransferOrigin::Clipboard, TransferDirection::Download) => (
            work.grants.can_clipboard_read() && work.grants.can_files_read(),
            en(
                "To receive clipboard files, connect with “Read clipboard” and “Read files” turned on.",
            ),
        ),
        (TransferOrigin::Direct, TransferDirection::Upload) => (
            work.grants.can_files_write(),
            en("“Write files” is required to resume uploads."),
        ),
        (TransferOrigin::Direct, TransferDirection::Download) => (
            work.grants.can_files_read(),
            en("“Read files” is required to resume downloads."),
        ),
    };
    (allowed, (!allowed).then_some(refusal))
}

fn show_offers(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("File offers"), &[]);
    let controller = controls_files(work);
    let grants = &work.grants;
    let can_send = controller && grants.can_clipboard_write() && grants.can_files_write();
    let can_accept = controller && grants.can_clipboard_read() && grants.can_files_read();
    if !controller {
        rows::note_row(ui, tr("Take control of the second desktop to transfer files."));
    } else if !grants.can_files_read() && !grants.can_files_write() {
        rows::note_row(
            ui,
            tr("File sharing requires “Read files” or “Write files” on the PC."),
        );
    }

    // Nothing reads the clipboard's files or the file system on its own: the person picks a file, and
    // both live grants must hold before that is offered.
    if crate::device::HAS_FILES {
        let mut lines = vec![Line::facts(tr("Only the file you choose is sent."))];
        if controller && !can_send {
            lines.push(Line::facts(if grants.can_clipboard_write() {
                tr("Uploading files requires “Write files” on this PC.")
            } else {
                tr("Requires “Write clipboard” on the PC.")
            }));
        }
        let name = tr("Send file via clipboard");
        let upload = [
            Act::new(Id::unique(FILES_CLIPBOARD_UPLOAD_ID), tr("Upload"))
                .said(name)
                .enabled(can_send),
        ];
        if rows::row(ui, name, &lines, &upload).is_some() {
            intents.push(WorkIntent::UploadClipboardFile);
        }
    } else {
        rows::note_row(ui, tr("This device cannot send files via the clipboard."));
    }

    if work.file_offers.is_empty() {
        rows::note_row(ui, tr("No pending file offers."));
        return;
    }
    if controller && !can_accept {
        rows::note_row(
            ui,
            if grants.can_clipboard_read() {
                tr("Downloading files requires “Read files” on this PC.")
            } else {
                tr("Requires “Read clipboard” on the PC.")
            },
        );
    }
    for offer in &work.file_offers {
        show_offer(ui, offer, can_accept, intents);
    }
}

fn show_offer(ui: &mut Ui, offer: &WorkFileOffer, can_accept: bool, intents: &mut Vec<WorkIntent>) {
    let source = if offer.source_label.is_empty() {
        tr("Second desktop clipboard")
    } else {
        tr(&offer.source_label)
    };
    let facts = format!("{} · {source}", format_bytes(offer.size_bytes));
    let mut lines = vec![Line::facts(facts)];
    // The words that accept it, while it can still be accepted.
    let accept = match &offer.state {
        WorkFileOfferState::Accepted => None,
        WorkFileOfferState::Pending if offer.accepted => None,
        WorkFileOfferState::Negotiating => {
            lines.push(Line::state(true, tr("Negotiating…")));
            None
        }
        WorkFileOfferState::Pending => Some(tr("Accept")),
        WorkFileOfferState::Failed(error) => {
            lines.push(Line::bad(tr("Negotiation failed")));
            if !error.is_empty() {
                lines.push(Line::facts(tr(error)));
            }
            Some(tr("Retry"))
        }
    };
    let Some(accept) = accept else {
        if !matches!(offer.state, WorkFileOfferState::Negotiating) {
            lines.push(Line::state(true, tr("Accepted")));
        }
        rows::row(ui, &offer.name, &lines, &[]);
        return;
    };
    let offer_id = offer.offer_id;
    let acts = [
        Act::new(Id::unique(("work-files-accept-offer", offer_id)), accept).enabled(can_accept),
        Act::new(
            Id::unique(("work-files-decline-offer", offer_id)),
            tr("Decline"),
        ),
    ];
    match rows::row(ui, &offer.name, &lines, &acts) {
        Some(0) => intents.push(WorkIntent::AcceptFileOffer { offer_id }),
        Some(_) => intents.push(WorkIntent::DeclineFileOffer { offer_id }),
        None => {}
    }
}

fn show_transfers(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("Transfers"), &[]);
    if work.transfers.is_empty() {
        rows::note_row(ui, tr("No active or resumable transfers."));
        return;
    }
    for transfer in &work.transfers {
        group_row(ui, |ui| show_transfer(ui, transfer, work, intents));
    }
}

fn show_transfer(
    ui: &mut Ui,
    transfer: &WorkFileTransfer,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let direction = match transfer.direction {
        TransferDirection::Upload => tr("Upload"),
        TransferDirection::Download => tr("Download"),
    };
    let (dot, status) = match transfer.status {
        TransferStatus::AwaitingConsent => (*WARN, tr("Awaiting consent")),
        TransferStatus::InProgress => (*MOON, tr("In progress")),
        TransferStatus::PausedResumable => (*OUTLINE, tr("Paused · resumable")),
        TransferStatus::VerifyingIntegrity => (*MOON, tr("Verifying integrity")),
        TransferStatus::CompletedVerified => (*OK, tr("Completed · verified")),
        TransferStatus::FailedIntegrity => (*ERROR, tr("Integrity failed")),
        TransferStatus::FailedPublication => (*ERROR, tr("Upload failed")),
        TransferStatus::Cancelled => (*OUTLINE, tr("Cancelled")),
    };
    let resumable = matches!(
        transfer.status,
        TransferStatus::AwaitingConsent | TransferStatus::PausedResumable
    );
    let open = resumable
        || matches!(
            transfer.status,
            TransferStatus::InProgress | TransferStatus::VerifyingIntegrity
        );
    let along = if transfer.bytes_total == 0 {
        0.0
    } else {
        (transfer.bytes_done as f32 / transfer.bytes_total as f32).clamp(0.0, 1.0)
    };
    let done = format!(
        "{} / {} · {:.0}%",
        format_bytes(transfer.bytes_done),
        format_bytes(transfer.bytes_total),
        along * 100.0
    );
    let mut facts = vec![status, direction];
    if transfer.integrity_verified && transfer.status != TransferStatus::CompletedVerified {
        facts.push(tr("Integrity verified"));
    }
    let mut lines = vec![Line::facts(facts.join(" · ")).dot(dot)];
    lines.push(Line::facts(if open {
        done.clone()
    } else {
        format_bytes(transfer.bytes_total)
    }));
    if let Some(detail) = transfer.detail.as_deref().filter(|s| !s.is_empty()) {
        lines.push(Line::facts(tr(detail)));
    }
    let (granted, missing) = transfer_resume_access(work, transfer);
    if resumable {
        lines.extend(missing.map(|missing| Line::warn(tr(missing))));
    }

    let id = transfer.transfer_id;
    let mut acts = Vec::new();
    if transfer.status == TransferStatus::InProgress {
        acts.push(Act::new(Id::unique(("work-files-pause", id)), tr("Pause")));
    } else if resumable {
        let asks =
            transfer.requires_fresh_consent || transfer.status == TransferStatus::AwaitingConsent;
        let words = if asks {
            tr("Consent & resume")
        } else {
            tr("Resume")
        };
        acts.push(Act::new(Id::unique(("work-files-resume", id)), words).enabled(granted));
    }
    if open {
        acts.push(Act::new(Id::unique(("work-files-cancel", id)), tr("Cancel")).tone(Tone::Danger));
    }
    let used = rows::words_and_acts(ui, &transfer.name, &lines, &acts);
    if open {
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        rows::progress(ui, along, &done);
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    }
    match used {
        Some(n) if n + 1 == acts.len() => {
            intents.push(WorkIntent::CancelTransfer { transfer_id: id });
        }
        Some(_) if resumable => intents.push(WorkIntent::ResumeTransfer { transfer_id: id }),
        Some(_) => intents.push(WorkIntent::PauseTransfer { transfer_id: id }),
        None => {}
    }
}

fn show_shared_folders(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    let can_read = controls_files(work) && work.grants.can_files_read();
    let can_write = controls_files(work) && work.grants.can_files_write();
    let refresh = [Act::lone(
        Id::unique(FILES_REFRESH_SHARES_ID),
        Icon::Refresh,
        tr("Refresh"),
    )
    .enabled(can_read || can_write)];
    if rows::heading(ui, tr("Shared folders"), &refresh).is_some() {
        intents.push(WorkIntent::RefreshSharedFolders);
    }
    if work.shared_folders.is_empty() {
        rows::note_row(ui, tr("No shared folders configured for this device."));
        return;
    }
    for folder in &work.shared_folders {
        let open =
            work.file_browser.active_share_id == Some(folder.share_id) && folder.share_id != 0;
        show_shared_folder(ui, folder, open, can_read, can_write, intents);
    }
    if can_write {
        rows::note_row(ui, tr("Drag and drop files onto a second desktop window to upload."));
    }
}

fn show_shared_folder(
    ui: &mut Ui,
    folder: &WorkSharedFolder,
    open: bool,
    can_read: bool,
    can_write: bool,
    intents: &mut Vec<WorkIntent>,
) {
    let mut facts = vec![access_words(folder.read_only)];
    if folder.mounted {
        facts.push(tr("Mounted"));
    }
    let mut acts = Vec::new();
    if can_read {
        let id = Id::unique(("work-files-browse-folder", folder.id.as_str()));
        let (words, tone) = if open {
            (tr("Browsing"), Tone::Selected)
        } else {
            (tr("Browse"), Tone::Quiet)
        };
        acts.push(Act::new(id, words).tone(tone));
    }
    // A folder that can only be written to is still a place to upload to.
    if can_write && !folder.read_only && folder.share_id != 0 {
        let id = Id::unique(("work-files-upload-share", folder.share_id));
        acts.push(Act::new(id, tr("Upload")));
    }
    let lines = [Line::facts(facts.join(" · "))];
    match rows::row(ui, &folder.name, &lines, &acts) {
        Some(0) if can_read => intents.push(WorkIntent::BrowseSharedFolder {
            folder_id: folder.id.clone(),
        }),
        Some(_) => intents.push(WorkIntent::UploadFilesToShare {
            share_id: folder.share_id,
            parent_entry: None,
        }),
        None => {}
    }
}

fn access_words(read_only: bool) -> &'static str {
    if read_only {
        tr("Read-only")
    } else {
        tr("Read & write")
    }
}

/// The folder that is open: the way to it, what is in it, and what can be put there.
fn show_folder(ui: &mut Ui, work: &WorkHostState, share_id: u64, intents: &mut Vec<WorkIntent>) {
    let browser = &work.file_browser;
    let can_read = controls_files(work) && work.grants.can_files_read();
    let can_write = controls_files(work) && work.grants.can_files_write();
    let here = browser.current_parent_entry();
    let title = if browser.active_share_name.is_empty() {
        tr("Shared folder")
    } else {
        browser.active_share_name.as_str()
    };
    let go = |parent_entry, cursor| WorkIntent::BrowseDirectory {
        share_id,
        parent_entry,
        cursor,
    };
    let mut acts = vec![
        Act::lone(
            Id::unique(FILES_REFRESH_DIR_ID),
            Icon::Refresh,
            tr("Refresh"),
        )
        .enabled(can_read),
    ];
    if can_write && !browser.active_share_read_only {
        acts.push(Act::new(Id::unique(FILES_UPLOAD_ID), tr("Upload")));
    }
    match rows::heading(ui, title, &acts) {
        Some(0) => intents.push(go(here, None)),
        Some(_) => intents.push(WorkIntent::UploadFilesToShare {
            share_id,
            parent_entry: here,
        }),
        None => {}
    }
    if !browser.breadcrumbs.is_empty() {
        let root = Act::new(Id::unique(("work-files-crumb-root", share_id)), title);
        let mut crumbs = vec![root.icon(Icon::Folder).tone(Tone::Plain).enabled(can_read)];
        for (n, crumb) in browser.breadcrumbs.iter().enumerate() {
            let last = n + 1 == browser.breadcrumbs.len();
            let id = Id::unique(("work-files-crumb", share_id, n));
            let tone = if last { Tone::Bare } else { Tone::Plain };
            crumbs.push(
                Act::new(id, &crumb.label)
                    .icon(Icon::Right)
                    .tone(tone)
                    .enabled(can_read),
            );
        }
        match rows::acts(ui, &crumbs, false) {
            Some(0) => intents.push(go(None, None)),
            Some(n) => intents.push(go(browser.breadcrumbs[n - 1].entry_id, None)),
            None => {}
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    }
    if browser.loading {
        rows::busy_row(ui, tr("Loading…"));
    }
    if let Some(error) = browser.error.as_deref().filter(|s| !s.is_empty()) {
        rows::row(ui, "", &[Line::bad(tr(error))], &[]);
    }
    let more = browser.next_cursor.as_deref().filter(|s| !s.is_empty());
    // A page can be empty before the last one: the PC leaves out links and other special files.
    if browser.entries.is_empty() && more.is_none() && !browser.loading {
        rows::note_row(ui, tr("This folder is empty."));
    }
    let can_download = can_read && work.capabilities.files_download;
    for entry in &browser.entries {
        if show_entry(ui, entry, can_read, can_download) {
            intents.push(if entry.is_dir {
                go(Some(entry.entry_id), None)
            } else {
                WorkIntent::DownloadSharedFile {
                    share_id,
                    entry_id: entry.entry_id,
                    name: entry.name.clone(),
                }
            });
        }
    }
    if let Some(cursor) = more {
        let count = browser.entries.len().to_string();
        let words = trf("Load more ({} shown)", &[&count]);
        let more =
            Act::new(Id::unique(FILES_LOAD_MORE_ID), &words).enabled(can_read && !browser.loading);
        if rows::row(ui, "", &[], &[more]).is_some() {
            intents.push(go(here, Some(cursor.to_owned())));
        }
    }
}

/// A file or folder in the open one. Answers whether it is to be opened or downloaded.
fn show_entry(ui: &mut Ui, entry: &WorkBrowseEntry, can_read: bool, can_download: bool) -> bool {
    let id = entry.entry_id;
    let mut facts = vec![if entry.is_dir {
        tr("Folder").to_owned()
    } else {
        format_bytes(entry.size_bytes)
    }];
    if !entry.modified_label.is_empty() {
        facts.push(entry.modified_label.clone());
    }
    let act = if entry.is_dir {
        Act::new(Id::unique(("work-files-open-dir", id)), tr("Open")).enabled(can_read)
    } else {
        Act::new(Id::unique(("work-files-download", id)), tr("Download")).enabled(can_download)
    };
    let lines = [Line::facts(facts.join(" · "))];
    rows::row(ui, &entry.name, &lines, &[act]).is_some()
}

fn show_drives(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    let supported = work.capabilities.drive_mounts;
    // An older host cannot mount any: there is nothing to say about drives then.
    if !supported && work.drive_mounts.is_empty() {
        return;
    }
    rows::section_gap(ui);
    rows::heading(ui, tr("Selected drive mounts"), &[]);
    if !supported {
        rows::note_row(
            ui,
            tr("Selected drive mounting is not yet supported by this host."),
        );
    } else if !work.grants.can_mount() {
        rows::note_row(ui, tr("Drive mounts need permission on the PC."));
    } else if work.drive_mounts.is_empty() {
        rows::note_row(ui, tr("No local drives selected for mounting."));
    }
    let can_mount = supported && work.grants.can_mount();
    for mount in &work.drive_mounts {
        show_drive(ui, mount, can_mount, intents);
    }
}

fn show_drive(ui: &mut Ui, mount: &WorkDriveMount, can_mount: bool, intents: &mut Vec<WorkIntent>) {
    let mut facts = vec![access_words(mount.read_only)];
    if mount.mounted {
        facts.push(tr("Mounted"));
    }
    let words = if mount.mounted {
        tr("Unmount")
    } else {
        tr("Mount")
    };
    let id = Id::unique(("work-files-toggle-mount", mount.id.as_str()));
    let toggle = [Act::new(id, words).enabled(can_mount)];
    let lines = [Line::facts(facts.join(" · "))];
    if rows::row(ui, &mount.label, &lines, &toggle).is_some() {
        intents.push(WorkIntent::ToggleDriveMount {
            mount_id: mount.id.clone(),
            mount: !mount.mounted,
        });
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
