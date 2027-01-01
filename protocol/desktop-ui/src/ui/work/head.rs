//! The head of Work's page: what the workstation is doing, the PC's name, one line of facts, what has
//! to be known first, and the actions that fit the state. It stands above every section. Nothing here
//! starts a stream on its own. A PC without a workstation has the same head with other lines.

use egui::{Id, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use crate::hosts::Host;
use crate::strings::{en, tr, trf};
use crate::theme::{ACCENT_TEXT, ERROR, OK, ON_SURFACE, ON_SURFACE_VARIANT, WARN, space};
use crate::ui::Icon;
use crate::ui::design_tokens as t;
use crate::ui::frame::Form;
use crate::ui::stage::{self, Line};
use crate::ui::widgets::{self, Size, Tone};

use super::WorkUiState;
use super::dialogs::WorkDialog;
use super::model::{WorkHostState, WorkIntent, WorkSessionPhase};
use super::rows::{self, Act, Item};

pub const ACTION_START_ID: &str = "work-action-start";
pub const ACTION_RESUME_ID: &str = "work-action-resume";
pub const ACTION_WATCH_ID: &str = "work-action-watch";
pub const ACTION_CANCEL_ID: &str = "work-action-cancel";
pub const ACTION_HANDOFF_ID: &str = "work-action-handoff";
pub const ACTION_DISCONNECT_ID: &str = "work-action-disconnect";
pub const ACTION_RESTART_ID: &str = "work-action-restart";
pub const ACTION_END_ID: &str = "work-action-end";
pub const ACTION_REFRESH_ID: &str = "work-action-refresh";
pub const ACTION_MORE_ID: &str = "work-action-more";

/// The PC's own page.
pub(super) const DETAILS_ID: &str = "work-pc-details";
/// The PC's name with its state.
pub(super) const TITLE_ID: &str = "work-pc-title";
/// The name keeps this much beside the words of Details. With less, Details is its icon.
const NAME_LEAST: f32 = 280.0;
/// A note says everything it has to say, but never more than this.
const NOTE_ROWS: usize = 8;

/// What stands over a page's actions, whatever is the case.
pub(super) struct Head {
    pub status: Line,
    /// It is still under way: a spinner stands for the dot.
    pub busy: bool,
    /// Its facts, then what has to be known.
    pub lines: Vec<Line>,
}

impl Head {
    /// Draws the head and answers whether Details was used. The actions come next.
    pub(super) fn show(self, ui: &mut Ui, pc: &Host) -> bool {
        let low = Form::of(ui.ctx()).is_low();
        let (over_title, over_line, over_actions) = if low {
            (2.0, 4.0, crate::theme::plugin_metrics::gap(space::L))
        } else {
            (6.0, 8.0, crate::theme::plugin_metrics::gap(space::XL))
        };
        show_line(ui, &self.status, self.busy);
        ui.add_space(over_title);
        let details = show_name(ui, pc.display_name(), &self.status.words);
        for line in &self.lines {
            ui.add_space(over_line);
            show_line(ui, line, false);
        }
        ui.add_space(over_actions);
        details
    }
}

/// Facts in the head: quiet, and whole.
pub(super) fn note(words: impl Into<String>) -> Line {
    Line::new(words, *ON_SURFACE_VARIANT).rows(NOTE_ROWS)
}

fn show_line(ui: &mut Ui, line: &Line, busy: bool) {
    let room = ui.available_width();
    let set = stage::line_galley(ui, line, room);
    let (rect, response) = ui.allocate_exact_size(vec2(room, set.size().y), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &line.words));
    stage::paint_line(ui.painter(), rect.min, line, set);
    if busy {
        let dot = Rect::from_center_size(
            pos2(rect.left() + 4.0, rect.top() + t::TYPE_BODY_LINE / 2.0),
            egui::Vec2::splat(12.0),
        );
        widgets::spinner(&mut ui.new_child(UiBuilder::new().max_rect(dot)), 6.0);
    }
}

/// The PC's name as every stage sets its title, with the way to the PC's own page at the end.
fn show_name(ui: &mut Ui, name: &str, status: &str) -> bool {
    let room = ui.available_width();
    let id = Id::unique(DETAILS_ID);
    let named = Act::new(id, tr("Details"))
        .icon(Icon::Info)
        .tone(Tone::Plain);
    let details =
        if room - named.width(ui) - crate::theme::plugin_metrics::gap(space::L) >= NAME_LEAST {
            named
        } else {
            Act::lone(id, Icon::Info, tr("Details"))
        };
    let details_w = details.width(ui);
    let title = stage::title(
        ui,
        name,
        room - details_w - crate::theme::plugin_metrics::gap(space::L),
    );
    let cut = title.elided;
    let height = title.size().y.max(t::SIZE_TOUCH_MIN);
    let (rect, _) = ui.allocate_exact_size(vec2(room, height), Sense::hover());
    let place = Rect::from_min_size(rect.min, title.size());
    let response = ui.interact(place, Id::unique(TITLE_ID), Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Heading, true, format!("{name}, {status}"))
    });
    ui.painter().galley(rect.min, title, *ON_SURFACE);
    if cut {
        let _ = response.on_hover_text(name);
    }
    // Beside the first row of the name.
    let at = pos2(rect.right() - details_w, rect.top() + 2.0);
    let at = Rect::from_min_size(at, vec2(details_w, t::SIZE_TOUCH_MIN));
    details.show(ui, at)
}

/// Where the PC is reached, while no workstation says more.
pub(super) fn online(pc: &Host) -> Line {
    let words = pc.path().map_or_else(
        || tr("Online").to_owned(),
        |path| trf("Online · {}", &[&tr(crate::ui::pcs::path_words(path))]),
    );
    Line::new(words, *ON_SURFACE).dot(*OK)
}

/// Something the head offers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Do {
    Start,
    Resume,
    Cancel,
    Handoff,
    Watch,
    Disconnect,
    End,
    Refresh,
    More,
}

/// The head of a PC whose workstation is known, with the actions for its state.
pub(super) fn show(
    state: &mut WorkUiState,
    ui: &mut Ui,
    pc: &Host,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let mut lines: Vec<Line> = facts(work).into_iter().collect();
    lines.extend(notes(work));
    let head = Head {
        status: status(pc, work),
        busy: is_waiting(work.phase),
        lines,
    };
    state.details_asked |= head.show(ui, pc);
    show_actions(state, ui, work, intents);
    if let Some((_, detail)) = work
        .status_notice
        .as_deref()
        .and_then(|notice| notice.split_once("\n\n"))
    {
        let id = Id::unique(("work-error-details", pc.id, work.generation, detail));
        if crate::ui::dialogs::error_details::expanded(ui, id, false) {
            ui.label(egui::RichText::new(detail).color(ON_SURFACE_VARIANT));
        }
    }
}

fn is_waiting(phase: WorkSessionPhase) -> bool {
    matches!(
        phase,
        WorkSessionPhase::Checking | WorkSessionPhase::Starting
    )
}

/// Nothing runs that could be joined or resumed.
fn is_idle(phase: WorkSessionPhase) -> bool {
    matches!(phase, WorkSessionPhase::Idle | WorkSessionPhase::Ended)
}

fn phase_words(phase: WorkSessionPhase) -> &'static str {
    match phase {
        WorkSessionPhase::Idle => en("Ready to start the second desktop"),
        WorkSessionPhase::Checking => en("Checking whether the second desktop is ready"),
        WorkSessionPhase::Starting => en("Starting second desktop"),
        WorkSessionPhase::Active => en("Second desktop is active"),
        WorkSessionPhase::Detached => en("Second desktop is running in the background"),
        WorkSessionPhase::Blocked => en("Second desktop paused for safety"),
        WorkSessionPhase::Ended => en("Second desktop ended · Ready to start again"),
    }
}

/// The host's own words for its state, or ours.
fn summary(work: &WorkHostState) -> &str {
    if work.readiness.summary.is_empty() {
        tr(phase_words(work.phase))
    } else {
        tr(&work.readiness.summary)
    }
}

fn status(pc: &Host, work: &WorkHostState) -> Line {
    if is_idle(work.phase) {
        return online(pc);
    }
    let dot = match work.phase {
        // The spinner stands there.
        WorkSessionPhase::Checking | WorkSessionPhase::Starting => egui::Color32::TRANSPARENT,
        WorkSessionPhase::Blocked => *ERROR,
        WorkSessionPhase::Active if !work.readiness.ready => *WARN,
        _ => *OK,
    };
    Line::new(summary(work), *ON_SURFACE).dot(dot).rows(2)
}

fn counted(count: usize, one: &'static str, many: &'static str) -> String {
    if count == 1 {
        tr(one).to_owned()
    } else {
        trf(many, &[&count.to_string()])
    }
}

/// One line of facts under the PC's name.
fn facts(work: &WorkHostState) -> Option<Line> {
    let words = match work.phase {
        WorkSessionPhase::Idle | WorkSessionPhase::Ended => summary(work).to_owned(),
        WorkSessionPhase::Checking | WorkSessionPhase::Starting => {
            tr("Checking that the second desktop is separate from the rest of the PC…").to_owned()
        }
        WorkSessionPhase::Blocked => return None,
        WorkSessionPhase::Active | WorkSessionPhase::Detached => {
            let mut parts = Vec::new();
            let apps = work.running_app_names().len();
            if apps > 0 {
                parts.push(counted(apps, en("1 app"), en("{} apps")));
            }
            let displays = super::overview::display_count(work);
            if displays > 0 {
                parts.push(counted(displays, en("1 display"), en("{} displays")));
            }
            if let Some(controller) = work.controller.as_ref().filter(|c| !c.is_self) {
                parts.push(format!("{} · {}", tr("In control"), controller.device));
            }
            parts.join(" · ")
        }
    };
    (!words.is_empty()).then(|| note(words))
}

/// What has to be known before going on.
fn notes(work: &WorkHostState) -> Vec<Line> {
    let mut notes = Vec::new();
    let mut add = |words: &str, ink| notes.push(Line::new(words, ink).rows(NOTE_ROWS));
    if work.phase == WorkSessionPhase::Blocked {
        add(
            tr("The second desktop paused because the PC’s safety checks or your permissions changed."),
            *ERROR,
        );
    }
    if let Some(notice) = work.status_notice.as_deref().filter(|s| !s.is_empty()) {
        let lead = notice.split_once("\n\n").map_or(notice, |(lead, _)| lead);
        add(tr(lead), *ACCENT_TEXT);
    }
    let quiet = *ON_SURFACE_VARIANT;
    let control = work.grants.can_control();
    if !control && !work.grants.can_watch() {
        add(tr("This device can’t view the second desktop on this PC."), quiet);
    } else if !control && is_idle(work.phase) {
        add(
            tr("Waiting for a device with Control access to start the second desktop."),
            quiet,
        );
    } else if !control && work.phase == WorkSessionPhase::Detached {
        add(
            tr("Waiting for a device with Control access to resume the second desktop."),
            quiet,
        );
    }
    // Who is in already has been let in.
    let inside = work.phase == WorkSessionPhase::Active
        && (work.self_is_controller() || work.self_is_viewer());
    if !inside && is_waiting(work.phase) && work.grants.approval_required {
        add(tr("Approve this device on the PC to connect."), *WARN);
    }
    if !inside && !is_waiting(work.phase) {
        if work.grants.local_auth_required {
            add(
                tr(
                    "Local biometric or PIN verification on this device is required before attaching.",
                ),
                *WARN,
            );
        }
        if work.grants.approval_required {
            add(
                tr(
                    "Local approval on the PC is required before starting, resuming, or taking control.",
                ),
                *WARN,
            );
        }
    }
    let lost = work.phase == WorkSessionPhase::Blocked
        || (work.phase == WorkSessionPhase::Active && !work.readiness.ready);
    let next = work.readiness.next_step.as_deref();
    let next = next.filter(|s| !s.is_empty()).map(tr).or_else(|| {
        lost.then(|| tr("Open Second desktop on the PC to check this device’s access and the safety checks."))
    });
    if let Some(next) = next {
        add(&trf("Next step: {}", &[&next]), quiet);
    }
    notes
}

/// What can be done now, the main thing first.
fn offers(work: &WorkHostState) -> Vec<Do> {
    let control = work.grants.can_control();
    let mut offers = Vec::new();
    match work.phase {
        WorkSessionPhase::Idle | WorkSessionPhase::Ended if control => offers.push(Do::Start),
        WorkSessionPhase::Detached if control => offers.push(Do::Resume),
        WorkSessionPhase::Starting => offers.push(Do::Cancel),
        WorkSessionPhase::Active if work.self_is_controller() => {
            return vec![Do::Disconnect, Do::End, Do::More];
        }
        WorkSessionPhase::Active if work.self_is_viewer() => offers.push(Do::Disconnect),
        WorkSessionPhase::Active => {
            if control {
                offers.push(Do::Handoff);
            }
            if work.grants.can_watch() {
                offers.push(Do::Watch);
            }
        }
        _ => {}
    }
    offers.push(Do::Refresh);
    offers
}

fn show_actions(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let ready = work.readiness.ready;
    let offers = offers(work);
    let more = Id::unique(ACTION_MORE_ID);
    let main = |id: &'static str, words: &'static str| {
        Act::new(Id::unique(id), words)
            .tone(Tone::Primary)
            .size(Size::PLAY)
    };
    let other =
        |id: &'static str, words: &'static str| Act::new(Id::unique(id), words).size(Size::STAGE);
    let acts: Vec<Act<'_>> = offers
        .iter()
        .map(|offer| match offer {
            Do::Start => main(ACTION_START_ID, tr("Start")).icon(Icon::Play),
            Do::Resume => main(ACTION_RESUME_ID, tr("Resume")).icon(Icon::Play),
            Do::Cancel => other(ACTION_CANCEL_ID, tr("Cancel")),
            Do::Handoff => main(ACTION_HANDOFF_ID, tr("Continue here")).enabled(ready),
            Do::Watch if work.grants.can_control() => other(ACTION_WATCH_ID, tr("Watch"))
                .icon(Icon::Eye)
                .enabled(ready),
            Do::Watch => main(ACTION_WATCH_ID, tr("Watch"))
                .icon(Icon::Eye)
                .enabled(ready),
            Do::Disconnect => other(ACTION_DISCONNECT_ID, tr("Leave"))
                .icon(Icon::Exit)
                .hint(tr("Keeps the second desktop running on the PC.")),
            Do::End => other(ACTION_END_ID, tr("End second desktop"))
                .icon(Icon::Power)
                .tone(Tone::Danger),
            Do::Refresh if offers.len() == 1 => {
                other(ACTION_REFRESH_ID, tr("Refresh status")).icon(Icon::Refresh)
            }
            Do::Refresh => Act::lone(
                Id::unique(ACTION_REFRESH_ID),
                Icon::Refresh,
                tr("Refresh status"),
            )
            .size(Size::STAGE),
            Do::More => Act::lone(more, Icon::Dots, tr("More")).size(Size::STAGE),
        })
        .collect();
    let used = rows::acts(ui, &acts, Form::of(ui.ctx()) == Form::Phone).map(|n| offers[n]);
    match used {
        Some(Do::Start) => intents.push(WorkIntent::Start),
        Some(Do::Resume) => intents.push(WorkIntent::Resume),
        Some(Do::Cancel) => intents.push(WorkIntent::CancelStart),
        Some(Do::Handoff) => intents.push(WorkIntent::Handoff),
        Some(Do::Watch) => intents.push(WorkIntent::Watch),
        Some(Do::Disconnect) => intents.push(WorkIntent::Disconnect),
        Some(Do::Refresh) => intents.push(WorkIntent::RefreshStatus),
        Some(Do::End) => state.open_dialog(WorkDialog::EndWorkstation {
            expected_generation: work.generation,
            expected_revision: work.revision,
            running_apps: work.running_app_names(),
        }),
        Some(Do::More) | None => {}
    }
    if offers.contains(&Do::More) {
        let items = [
            Item {
                key: ACTION_RESTART_ID,
                icon: Icon::Refresh,
                words: tr("Restart second desktop"),
            },
            Item {
                key: ACTION_REFRESH_ID,
                icon: Icon::Refresh,
                words: tr("Refresh status"),
            },
        ];
        match rows::menu(ui.ctx(), more, used == Some(Do::More), &items) {
            Some(0) => state.open_dialog(WorkDialog::RestartWorkstation {
                expected_generation: work.generation,
                expected_revision: work.revision,
                affected_apps: work.running_app_names(),
            }),
            Some(_) => intents.push(WorkIntent::RefreshStatus),
            None => {}
        }
    }
}
