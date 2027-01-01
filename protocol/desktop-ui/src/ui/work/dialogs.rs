//! Confirmed lifecycle and application handoff dialogs for Nightjar 8.0 Workstation Mode.
//!
//! Each one says what happens and to whom. What disrupts (`RestartWorkstation`, `EndWorkstation`,
//! `AppTransfer`, `ConfirmDesktopSharing`) always has Cancel focused first and needs an explicit answer before
//! it emits a [`WorkIntent`].

use egui::{Context, Id, Ui};
use rubylight_native_api::workstation::MAX_REAUTHORIZE_VIEWERS;

use crate::strings::{tr, trf};
use crate::theme::{ON_SURFACE, ON_SURFACE_VARIANT};
use crate::ui::widgets::Tone;

use super::model::{PresentationMode, WorkIntent};
use super::rows::{self, Act};

pub const WORK_DIALOG_MODAL_ID: &str = "work-lifecycle-modal";
pub const WORK_DIALOG_CANCEL_ID: &str = "work-dialog-cancel";
pub const WORK_DIALOG_CONFIRM_RESTART_ID: &str = "work-dialog-confirm-restart";
pub const WORK_DIALOG_CONFIRM_END_ID: &str = "work-dialog-confirm-end";
pub const WORK_DIALOG_CONFIRM_TRANSFER_ID: &str = "work-dialog-confirm-transfer";
pub const WORK_DIALOG_CONFIRM_DESKTOP_SHARING_ID: &str = "work-dialog-confirm-desktop-sharing";
pub const WORK_DIALOG_REAUTHORIZE_DESKTOP_SHARING_ID: &str =
    "work-dialog-reauthorize-desktop-sharing";
pub const WORK_DIALOG_SEPARATE_INSTANCE_ID: &str = "work-dialog-separate-instance";

/// Pending confirmation dialog inside the Work destination or stream toolbar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkDialog {
    /// Confirmed restart of workstation applications only (never reboots the PC).
    RestartWorkstation {
        expected_generation: u64,
        expected_revision: u64,
        affected_apps: Vec<String>,
    },
    /// Distinct confirmed sign-out of the workstation session, warning about unsaved documents.
    EndWorkstation {
        expected_generation: u64,
        expected_revision: u64,
        running_apps: Vec<String>,
    },
    /// Explicit handoff confirmation distinguishing separate instance vs document/session transfer.
    AppTransfer {
        app_id: u64,
        app_name: String,
        document_hint: Option<String>,
        affects_original: String,
        close_original_after_verify: bool,
    },
    /// Explicit confirmation before switching from App windows to Full Desktop or Single Monitor
    /// while viewers watch, bound to the exact generation, revision, target, and viewer visit IDs.
    ConfirmDesktopSharing {
        expected_generation: u64,
        expected_revision: u64,
        target: PresentationMode,
        viewer_visit_ids: Vec<u64>,
        viewer_count: usize,
        viewer_names: Vec<String>,
    },
}

/// Manages one active Work confirmation dialog with Cancel focused by default on open.
#[derive(Clone, Debug, Default)]
pub struct WorkDialogState {
    active: Option<WorkDialog>,
    focus_cancel: bool,
}

impl WorkDialogState {
    pub fn open(&mut self, dialog: WorkDialog) {
        self.active = Some(dialog);
        self.focus_cancel = true;
    }

    pub fn close(&mut self) {
        self.active = None;
        self.focus_cancel = false;
    }

    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub fn active(&self) -> Option<&WorkDialog> {
        self.active.as_ref()
    }

    /// Draws the active question, if any, and appends any confirmed [`WorkIntent`].
    pub fn show(&mut self, ctx: &Context, intents: &mut Vec<WorkIntent>) {
        let Some(dialog) = self.active.take() else {
            return;
        };
        let focus_cancel = std::mem::take(&mut self.focus_cancel);
        let mut answer = None;
        let should_close = rows::question(ctx, WORK_DIALOG_MODAL_ID, |ui| {
            show_words(ui, &dialog);
            let mut acts = vec![Act::new(Id::unique(WORK_DIALOG_CANCEL_ID), tr("Cancel"))];
            acts.extend(choices(&dialog));
            answer = rows::answers(ui, &acts, focus_cancel);
        });
        match answer {
            Some(0) => {}
            Some(n) => intents.push(answered(&dialog, n)),
            None if should_close => {}
            None => self.active = Some(dialog),
        }
    }
}

/// What a question asks, what comes of it, and who or what it is about.
fn show_words(ui: &mut Ui, dialog: &WorkDialog) {
    let (plain, quiet) = (*ON_SURFACE, *ON_SURFACE_VARIANT);
    match dialog {
        WorkDialog::RestartWorkstation { affected_apps, .. } => {
            rows::asks(ui, tr("Restart second desktop"));
            rows::body(
                ui,
                tr("Restarts the apps on the second desktop and keeps the PC running."),
                plain,
            );
            rows::body(
                ui,
                tr(
                    "Save any open work before restarting. The local PC desktop and running games stay untouched.",
                ),
                quiet,
            );
            show_names(ui, tr("Apps that will restart"), affected_apps);
        }
        WorkDialog::EndWorkstation { running_apps, .. } => {
            rows::asks(ui, tr("End second desktop"));
            rows::body(ui, tr("End the second desktop and lose any unsaved changes?"), plain);
            rows::body(
                ui,
                tr("Choose Leave to keep your apps running on the PC."),
                quiet,
            );
            show_names(ui, tr("Apps open on the second desktop"), running_apps);
        }
        WorkDialog::AppTransfer {
            app_name,
            document_hint,
            affects_original,
            ..
        } => {
            rows::asks(ui, &trf("Open or transfer {}", &[app_name]));
            rows::body(
                ui,
                tr(
                    "By default the app opens a separate copy. If you move a document, Nightjar checks that it opened on the second desktop before offering to close the original on the PC.",
                ),
                plain,
            );
            if let Some(document) = document_hint.as_deref().filter(|s| !s.is_empty()) {
                rows::body(ui, &trf("Document or session: {}", &[&document]), plain);
            }
            if !affects_original.is_empty() {
                rows::body(ui, affects_original, quiet);
            }
            rows::body(
                ui,
                tr(
                    "Automatic close of the original window on the physical PC is not supported by this host yet.",
                ),
                quiet,
            );
        }
        WorkDialog::ConfirmDesktopSharing {
            target,
            viewer_count,
            viewer_names,
            ..
        } => {
            let question = match target {
                PresentationMode::SingleMonitor { .. } => {
                    tr("Switch to monitor view while sharing?")
                }
                _ => tr("Switch to Full Desktop while sharing?"),
            };
            rows::asks(ui, question);
            let watching = if *viewer_count == 1 {
                tr("1 paired device is watching the second desktop.").to_owned()
            } else {
                trf(
                    "{} paired devices are watching the second desktop.",
                    &[&viewer_count.to_string()],
                )
            };
            rows::body(ui, &watching, plain);
            rows::body(
                ui,
                tr(
                    "Disconnect attached viewers to keep background windows private, or explicitly keep and reauthorize only the listed viewers for Full Desktop.",
                ),
                quiet,
            );
            show_names(ui, tr("Current audience"), viewer_names);
        }
    }
}

/// The names a question is about, under what they are.
fn show_names(ui: &mut Ui, heading: &str, names: &[String]) {
    if names.is_empty() {
        return;
    }
    rows::body(ui, heading, *ON_SURFACE_VARIANT);
    for name in names {
        rows::body(ui, &format!("• {name}"), *ON_SURFACE);
    }
}

/// The answers of a question besides Cancel.
fn choices(dialog: &WorkDialog) -> Vec<Act<'static>> {
    let act = |id: &'static str, words: &'static str| Act::new(Id::unique(id), words);
    match dialog {
        WorkDialog::RestartWorkstation { .. } => {
            vec![act(WORK_DIALOG_CONFIRM_RESTART_ID, tr("Restart second desktop")).tone(Tone::Primary)]
        }
        WorkDialog::EndWorkstation { .. } => {
            vec![act(WORK_DIALOG_CONFIRM_END_ID, tr("End second desktop")).tone(Tone::Danger)]
        }
        WorkDialog::AppTransfer { .. } => vec![
            act(
                WORK_DIALOG_SEPARATE_INSTANCE_ID,
                tr("Open separate instance"),
            ),
            act(WORK_DIALOG_CONFIRM_TRANSFER_ID, tr("Transfer to second desktop")).tone(Tone::Primary),
        ],
        WorkDialog::ConfirmDesktopSharing {
            viewer_visit_ids, ..
        } => vec![
            act(
                WORK_DIALOG_REAUTHORIZE_DESKTOP_SHARING_ID,
                tr("Keep & reauthorize listed viewers"),
            )
            .enabled(can_reauthorize(viewer_visit_ids)),
            act(
                WORK_DIALOG_CONFIRM_DESKTOP_SHARING_ID,
                tr("Disconnect viewers & switch"),
            )
            .tone(Tone::Danger),
        ],
    }
}

/// The host takes each viewer once, by a known visit, and only so many.
fn can_reauthorize(visits: &[u64]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    !visits.is_empty()
        && visits.len() <= MAX_REAUTHORIZE_VIEWERS
        && visits.iter().all(|&visit| visit != 0 && seen.insert(visit))
}

/// What the answer `n` does, counted with Cancel in front.
fn answered(dialog: &WorkDialog, n: usize) -> WorkIntent {
    match dialog {
        WorkDialog::RestartWorkstation {
            expected_generation,
            expected_revision,
            ..
        } => WorkIntent::RestartConfirmed {
            expected_generation: *expected_generation,
            expected_revision: *expected_revision,
        },
        WorkDialog::EndWorkstation {
            expected_generation,
            expected_revision,
            ..
        } => WorkIntent::EndConfirmed {
            expected_generation: *expected_generation,
            expected_revision: *expected_revision,
        },
        WorkDialog::AppTransfer { app_id, .. } if n == 1 => {
            WorkIntent::LaunchApp { app_id: *app_id }
        }
        // No host closes the original by itself yet, so nothing asks for it.
        WorkDialog::AppTransfer { app_id, .. } => WorkIntent::TransferApp {
            app_id: *app_id,
            close_original_after_verify: false,
        },
        WorkDialog::ConfirmDesktopSharing {
            expected_generation,
            expected_revision,
            target,
            viewer_visit_ids,
            ..
        } => WorkIntent::ConfirmDesktopSwitch {
            target: *target,
            expected_generation: *expected_generation,
            expected_revision: *expected_revision,
            viewer_visit_ids: viewer_visit_ids.clone(),
            reauthorize_viewers: n == 1,
        },
    }
}
