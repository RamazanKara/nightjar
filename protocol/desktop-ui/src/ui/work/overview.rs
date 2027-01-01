//! Work's Overview: the workspaces on one side; how the workstation is shown, who controls and who
//! watches it on the other, then what the PC verified.

use egui::{Id, Ui};
use nightjar_policy::workstation::panel::WorkspaceUi;
use rubylight_native_api::workspace::Template;

use crate::hosts::Host;
use crate::strings::{en, tr, trf};
use crate::ui::Icon;
use crate::ui::widgets::{Tone, group_row};

use super::WorkUiState;
use super::dialogs::WorkDialog;
pub use super::head::{
    ACTION_DISCONNECT_ID, ACTION_END_ID, ACTION_HANDOFF_ID, ACTION_MORE_ID, ACTION_REFRESH_ID,
    ACTION_RESTART_ID, ACTION_RESUME_ID, ACTION_START_ID, ACTION_WATCH_ID,
};
use super::model::{
    PresentationMode, ViewerChoices, WorkHostState, WorkIntent, WorkMember, WorkSessionPhase,
};
use super::rows::{self, Act, Line};

/// The choice between the whole desktop (0) and application windows (1): `rows::choice_id`.
pub const OVERVIEW_MODE_ID: &str = "work-overview-mode";
pub const INVITE_INPUT_ID: &str = "work-overview-invite-input";
pub const INVITE_SUBMIT_ID: &str = "work-overview-invite-submit";
const VIEWER_PICKER_ID: &str = "work-viewer-picker";
const VIEWER_REFRESH_ID: &str = "work-viewer-refresh";

pub fn show(
    state: &mut WorkUiState,
    ui: &mut Ui,
    pc: &Host,
    work: &WorkHostState,
    workspace_panel: &mut crate::workspaces::WorkspacePanel,
    intents: &mut Vec<WorkIntent>,
) {
    rows::columns(ui, |ui, side| {
        if side == 0 {
            show_workspaces(ui, pc, work, workspace_panel);
            return;
        }
        if matches!(
            work.phase,
            WorkSessionPhase::Active | WorkSessionPhase::Detached | WorkSessionPhase::Blocked
        ) {
            show_session(state, ui, pc, work, intents);
            rows::section_gap(ui);
        }
        show_details(ui, work);
    });
}

fn show_workspaces(
    ui: &mut Ui,
    pc: &Host,
    work: &WorkHostState,
    panel: &mut crate::workspaces::WorkspacePanel,
) {
    let connection = pc
        .native
        .workspace
        .as_deref()
        .map(|session| session as &dyn WorkspaceUi);
    // The live list comes with a controller's connection. Without one, the last known names stay.
    if panel.show_on_page(ui, connection, |_, _| {}) {
        return;
    }
    rows::heading(ui, tr("Workspaces"), &[]);
    if work.recent_workspaces.is_empty() {
        rows::note_row(ui, tr("No recent workspaces yet."));
        return;
    }
    for ws in &work.recent_workspaces {
        let facts = workspace_facts(ws.template, ws.apps, ws.displays);
        rows::row(ui, &ws.name, &[Line::facts(facts)], &[]);
    }
    rows::note_row(
        ui,
        tr("Workspace restore requires an active workspace catalog connection on this host."),
    );
}

/// "Development · 3 apps · 2 displays".
pub(crate) fn workspace_facts(template: Template, apps: u32, displays: u32) -> String {
    let apps = if apps == 1 {
        tr("1 app").to_owned()
    } else {
        trf("{} apps", &[&apps.to_string()])
    };
    let displays = if displays == 1 {
        tr("1 display").to_owned()
    } else {
        trf("{} displays", &[&displays.to_string()])
    };
    format!("{} · {apps} · {displays}", tr(template_label(template)))
}

/// Shows the whole desktop, or one display of it. While others watch application windows it asks first:
/// they would see everything on it.
pub(super) fn show_desktop(
    state: &mut WorkUiState,
    work: &WorkHostState,
    target: PresentationMode,
    unasked: WorkIntent,
    intents: &mut Vec<WorkIntent>,
) {
    let watching: Vec<&WorkMember> = work.viewers.iter().filter(|v| !v.is_self).collect();
    if watching.is_empty() {
        intents.push(unasked);
        return;
    }
    state.open_dialog(WorkDialog::ConfirmDesktopSharing {
        expected_generation: work.generation,
        expected_revision: work.revision,
        target,
        viewer_visit_ids: watching.iter().map(|v| v.visit_id).collect(),
        viewer_count: watching.len(),
        viewer_names: watching.iter().map(|v| v.device.clone()).collect(),
    });
}

/// The words for what is shown, whole desktop first, and which of them is current.
pub(super) fn presentation(work: &WorkHostState) -> ([&'static str; 2], Option<usize>) {
    let current = match work.presentation {
        PresentationMode::Desktop => Some(0),
        PresentationMode::AppWindows => Some(1),
        PresentationMode::SingleMonitor { .. } => None,
    };
    ([tr("Full Desktop"), tr("App windows")], current)
}

/// Switches to the choice `picked` of [`presentation`].
pub(super) fn present(
    state: &mut WorkUiState,
    work: &WorkHostState,
    picked: Option<usize>,
    intents: &mut Vec<WorkIntent>,
) {
    let (_, current) = presentation(work);
    if picked == current {
        return;
    }
    let target = match picked {
        Some(0) => PresentationMode::Desktop,
        Some(_) => PresentationMode::AppWindows,
        None => return,
    };
    let switch = WorkIntent::SwitchPresentation(target);
    if target == PresentationMode::Desktop {
        show_desktop(state, work, target, switch, intents);
    } else {
        intents.push(switch);
    }
}

fn show_presentation(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let name = tr("Presentation");
    let (labels, current) = presentation(work);
    let one_display = match work.presentation {
        PresentationMode::SingleMonitor { display_id } => work
            .displays
            .iter()
            .position(|d| d.id == display_id)
            .map(|n| super::displays::display_name(&work.displays[n], n)),
        _ => None,
    };
    let refusal = if !work.capabilities.desktop_presentation {
        Some(tr("Desktop presentation unavailable on host"))
    } else if !work.capabilities.multi_app {
        Some(tr("Multi-app windows unavailable on host"))
    } else {
        None
    };
    let owns = work.phase == WorkSessionPhase::Active
        && work.grants.can_control()
        && work.self_is_controller();
    if owns && refusal.is_none() {
        let lines: Vec<Line> = one_display.into_iter().map(Line::facts).collect();
        let id = Id::unique(OVERVIEW_MODE_ID);
        let picked = rows::choices_row(ui, id, name, &lines, &labels, current);
        present(state, work, picked, intents);
        return;
    }
    let shown = one_display.or_else(|| current.map(|n| labels[n].to_owned()));
    let mut lines = vec![Line::plain(shown.unwrap_or_default())];
    lines.extend(refusal.filter(|_| owns).map(Line::facts));
    // One way to show it is left while another one is current: it can still be chosen.
    let left = match (current, work.capabilities) {
        (Some(0), c) if c.multi_app => Some(1),
        (Some(1) | None, c) if c.desktop_presentation => Some(0),
        _ => None,
    };
    let act = left.filter(|_| owns).map(|n| {
        let id = rows::choice_id(Id::unique(OVERVIEW_MODE_ID), n);
        (n, Act::new(id, labels[n]))
    });
    let acts: Vec<Act<'_>> = act.iter().map(|(_, act)| *act).collect();
    if rows::row(ui, name, &lines, &acts).is_some() {
        present(state, work, act.map(|(n, _)| n), intents);
    }
}

fn show_session(
    state: &mut WorkUiState,
    ui: &mut Ui,
    pc: &Host,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    rows::heading(ui, tr("Devices in this session"), &[]);
    show_presentation(state, ui, work, intents);
    let controller = match &work.controller {
        Some(member) if member.is_self => tr("Your device").to_owned(),
        Some(member) => member.device.clone(),
        None => tr("None attached").to_owned(),
    };
    rows::value_row(ui, tr("In control"), &Line::facts(controller));

    let owns = work.phase == WorkSessionPhase::Active
        && work.grants.can_control()
        && work.self_is_controller();
    let invites = owns
        && state
            .active_attachment()
            .is_some_and(|tag| tag.host_id == pc.id && tag.generation == work.generation);
    if !invites {
        state.viewers = ViewerPicker::default();
    }
    state.viewers.show_row(ui, work, invites, intents);
    for viewer in &work.viewers {
        let name = if viewer.is_self {
            trf("{} (this device)", &[&viewer.device])
        } else {
            viewer.device.clone()
        };
        let since = Line::facts(tr(&viewer.since_label));
        let lines = if viewer.since_label.is_empty() {
            &[][..]
        } else {
            std::slice::from_ref(&since)
        };
        let id = Id::unique(("work-overview-remove-viewer", viewer.visit_id));
        let remove = [Act::new(id, tr("Remove")).tone(Tone::Danger)];
        let removable = owns && !viewer.is_self && viewer.visit_id != 0;
        let acts = if removable { &remove[..] } else { &[] };
        if rows::row(ui, &name, lines, acts).is_some() {
            intents.push(WorkIntent::RemoveViewer {
                visit_id: viewer.visit_id,
            });
        }
    }
    if invites {
        state
            .viewers
            .show_choices(ui, &work.viewer_choices, intents);
        state
            .browser
            .show(ui, pc, work, &mut state.browser_seconds, intents);
    }
}

#[derive(Clone, Default)]
pub(super) struct ViewerPicker {
    expanded: bool,
    manual_key: String,
}

impl std::fmt::Debug for ViewerPicker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewerPicker")
            .field("expanded", &self.expanded)
            .finish_non_exhaustive()
    }
}

impl ViewerPicker {
    /// How many watch, and the button that opens the choices of [`Self::show_choices`].
    fn show_row(
        &mut self,
        ui: &mut Ui,
        work: &WorkHostState,
        invites: bool,
        intents: &mut Vec<WorkIntent>,
    ) {
        let name = trf("Viewers ({})", &[&work.viewers.len().to_string()]);
        let none = [Line::facts(tr("No viewers attached."))];
        let lines = if work.viewers.is_empty() {
            &none[..]
        } else {
            &[]
        };
        let invite = [
            Act::new(Id::unique(VIEWER_PICKER_ID), tr("Invite viewer")).tone(if self.expanded {
                Tone::Selected
            } else {
                Tone::Quiet
            }),
        ];
        let acts = if invites { &invite[..] } else { &[] };
        if rows::row(ui, &name, lines, acts).is_some() {
            self.expanded = !self.expanded;
            self.manual_key.clear();
            if self.expanded {
                intents.push(WorkIntent::RefreshViewers);
            }
        }
    }

    fn show_choices(
        &mut self,
        ui: &mut Ui,
        choices: &ViewerChoices,
        intents: &mut Vec<WorkIntent>,
    ) {
        if !self.expanded {
            return;
        }
        let refresh = [Act::lone(
            Id::unique(VIEWER_REFRESH_ID),
            Icon::Refresh,
            tr("Refresh"),
        )];
        let mut refreshed = false;
        match choices {
            ViewerChoices::Unloaded => rows::busy_row(ui, tr("Loading…")),
            ViewerChoices::Manual => self.show_manual(ui, intents),
            ViewerChoices::Devices(devices) => {
                let words = if devices.is_empty() {
                    tr("No paired devices are available to invite.")
                } else {
                    tr("On the invited device, choose Watch within 60 seconds.")
                };
                refreshed = rows::row(ui, "", &[Line::facts(words)], &refresh).is_some();
                for device in devices {
                    let invited = [Line::facts(tr("Invited"))];
                    let (lines, words) = if device.invited {
                        (&invited[..], tr("Invite again"))
                    } else {
                        (&[][..], tr("Invite"))
                    };
                    let id = Id::unique(("work-viewer-invite", &device.device));
                    if rows::row(ui, &device.name, lines, &[Act::new(id, words)]).is_some() {
                        intents.push(WorkIntent::InviteViewer {
                            device: device.device.clone(),
                        });
                    }
                }
            }
        }
        if refreshed {
            intents.push(WorkIntent::RefreshViewers);
        }
    }

    /// An older host cannot list its devices: their key is typed.
    fn show_manual(&mut self, ui: &mut Ui, intents: &mut Vec<WorkIntent>) {
        const MOST: usize = 256;
        group_row(ui, |ui| {
            let label = tr("Device key for the viewer you want to invite");
            rows::line(ui, &Line::facts(label));
            ui.add_space(crate::theme::plugin_metrics::gap(crate::theme::space::S));
            let id = Id::unique(INVITE_INPUT_ID);
            let field = rows::field(ui, id, &mut self.manual_key, "", MOST);
            crate::ui::widgets::name_for_readers(ui, &field, label, "");
            ui.add_space(crate::theme::plugin_metrics::gap(crate::theme::space::M));
            let device = self.manual_key.trim().to_owned();
            let invite =
                Act::new(Id::unique(INVITE_SUBMIT_ID), tr("Invite")).enabled(!device.is_empty());
            if rows::acts(ui, &[invite], false).is_some() {
                self.manual_key.clear();
                intents.push(WorkIntent::InviteViewer { device });
            }
        });
    }
}

fn show_details(ui: &mut Ui, work: &WorkHostState) {
    rows::heading(ui, tr("Details"), &[]);
    rows::value_row(ui, tr("Your device"), &Line::facts(tr(work.access_label())));
    for (ready, name, detail) in build_localized_readiness_checks(work) {
        let detail = detail.unwrap_or_else(|| {
            if ready {
                tr("Healthy").to_owned()
            } else {
                tr("Action needed").to_owned()
            }
        });
        rows::value_row(ui, &name, &Line::state(ready, detail));
    }
    let provider = if !work.readiness.session_provider.is_empty() {
        tr(&work.readiness.session_provider)
    } else if work.readiness.isolation_verified {
        tr("Second desktop verified")
    } else {
        ""
    };
    let wan = if work.grants.wan {
        tr("Internet access allowed")
    } else {
        ""
    };
    let parts: Vec<&str> = [
        work.readiness.windows_edition.as_str(),
        provider,
        work.readiness.encoder.as_str(),
        wan,
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect();
    if !parts.is_empty() {
        rows::note_row(ui, &parts.join(" · "));
    }
}

/// The displays the workstation runs with: the host's own count, or those it listed.
pub(super) fn display_count(work: &WorkHostState) -> usize {
    match work.readiness.display_count {
        0 => work.displays.len(),
        count => count as usize,
    }
}

/// What the PC verified: whether it holds, its name, and more about it.
fn build_localized_readiness_checks(work: &WorkHostState) -> Vec<(bool, String, Option<String>)> {
    let mut checks = vec![(
        work.readiness.isolation_verified,
        tr("Session isolation").to_owned(),
        Some(
            if work.readiness.isolation_verified {
                tr("Verified by host")
            } else {
                tr("Verification required on PC")
            }
            .to_owned(),
        ),
    )];
    if !work.readiness.checks.is_empty() {
        checks.extend(work.readiness.checks.iter().map(|c| {
            let detail = c.detail.as_deref().filter(|d| !d.is_empty());
            let detail = detail.map(|d| tr(d).to_owned());
            (c.ready, tr(&c.label).to_owned(), detail)
        }));
        return checks;
    }
    let display_count = display_count(work);
    if matches!(
        work.phase,
        WorkSessionPhase::Active | WorkSessionPhase::Detached
    ) {
        let displays_detail = if display_count == 1 {
            tr("1 virtual display").to_owned()
        } else {
            trf("{} virtual displays", &[&display_count.to_string()])
        };
        checks.push((
            work.readiness.ready,
            tr("Second desktop displays").to_owned(),
            Some(displays_detail),
        ));
    }
    // M2: Match runtime.rs:1367–1381 honestly — never show green "Isolated child channel ready"
    // from host capability alone; require controller role, live grant, capability, AND bound channel!
    let has_cap = work.capabilities.security_key;
    let has_grant = work
        .grants
        .has_peripheral(super::model::PeripheralClass::SecurityKey);
    if has_cap || has_grant {
        let is_controller = work.self_is_controller();
        let is_viewer = work.self_is_viewer();
        let (ready, detail) = if !has_cap {
            (
                false,
                if !work.readiness.isolation_verified {
                    tr("Waiting for host isolation verification")
                } else {
                    tr("Unavailable on host")
                },
            )
        } else if is_viewer || !work.grants.can_control() {
            (false, tr("Take control to use security keys"))
        } else if !has_grant {
            (false, tr("This device doesn’t have permission"))
        } else if !is_controller || !work.readiness.webauthn_channel_bound {
            (
                false,
                tr("Waiting for a secure connection to the device in control"),
            )
        } else {
            (true, tr("Isolated child channel ready"))
        };
        checks.push((
            ready,
            tr("Security keys (WebAuthn)").to_owned(),
            Some(detail.to_owned()),
        ));
    }
    checks
}

pub(crate) fn template_label(template: Template) -> &'static str {
    match template {
        Template::Development => en("Development"),
        Template::Office => en("Office"),
        Template::Creative => en("Creative"),
        Template::General => en("General"),
    }
}
