//! The Work page: the PC with its state, then the session it has open or how to get to one.

use nightjar_policy::workstation::panel::{State as PanelState, WorkspaceUi};

use super::head::{self, DETAILS_ID, Head};
use super::rows::{self, Act, Line};
use crate::ui::frame::Form;
use crate::ui::stage;
use crate::ui::*;

const CHECK: &str = "work-check";
const GAMES: &str = "work-games";
const PCS: &str = "work-pcs";
const WEB: &str = "work-web";

impl Launcher {
    /// The PC offers Work. Only a live controller view can supply a session and its actions.
    pub(in crate::ui) fn work_page(&mut self, ui: &mut Ui, pc: &Host, commands: &mut Vec<Command>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(work) = pc.native.work.as_ref() {
            self.work_check = None;
            self.focus_screen = false;
            let seconds = self.settings.work_browser_seconds;
            self.work_ui.browser_seconds = seconds;
            let intents = self
                .work_ui
                .show_bound(ui, pc, work, &mut self.workspace_panel, self.tv);
            self.work_intents.extend(intents);
            if self.work_ui.browser_seconds != seconds {
                self.settings.work_browser_seconds = self.work_ui.browser_seconds;
                commands.push(Command::SaveSettings);
            }
            let details = self.work_ui.take_details();
            self.after_details(ui, pc, details);
            return;
        }
        self.work_ui.reset();
        let connection = pc
            .native
            .workspace
            .as_deref()
            .map(|session| session as &dyn WorkspaceUi);
        let mut details = false;
        let width = rows::section_width(ui.available_width());
        let shown = self
            .workspace_panel
            .show_on_page(ui, connection, |ui, state| {
                // Loading or retrying has its own status in the panel.
                let connected = matches!(state, PanelState::Ready | PanelState::Saving);
                let status = if connected {
                    stage::Line::new(tr("Second desktop connected"), *ON_SURFACE).dot(*OK)
                } else {
                    head::online(pc)
                };
                details = Head {
                    status,
                    busy: false,
                    lines: Vec::new(),
                }
                .show(ui, pc);
                ui.add_space(crate::theme::plugin_metrics::gap(space::L));
                ui.set_max_width(width);
            });
        self.work_ui.overlay_open =
            rows::menu_is_open(ui.ctx()) || self.workspace_panel.is_asking();
        if shown {
            self.work_check = None;
            self.focus_screen = false;
        } else {
            details = self.work_without_session(ui, pc, commands);
        }
        self.after_details(ui, pc, details);
    }

    /// The way to the PC's own page, which keeps the focus for the way back.
    fn after_details(&mut self, ui: &Ui, pc: &Host, used: bool) {
        self.note_focus(ui, DETAILS_ID, false);
        if used {
            self.open(Screen::HostDetails(pc.id));
        }
    }

    fn note_focus(&mut self, ui: &Ui, key: &'static str, first: bool) {
        if let Some(response) = ui.ctx().read_response(Id::unique(key)) {
            self.focus_item(&response, key, first);
        }
    }

    /// Work on a PC no session is open on: what that means, and the ways on. Answers whether Details was
    /// used.
    fn work_without_session(
        &mut self,
        ui: &mut Ui,
        pc: &Host,
        commands: &mut Vec<Command>,
    ) -> bool {
        // The user-requested check covers the initial PC poll and its native read.
        // Regular background reads never put the button into a busy state.
        let checking = pc.checking || (self.work_check == Some(pc.id) && pc.native.loading);
        let web_ui = crate::host_page::web_ui_url(pc);
        self.keep_work_focus(ui, checking, matches!(web_ui, Some(Ok(_))));
        if !checking {
            self.work_check = None;
        }

        let (title, body) = without_session(pc);
        let details = Head {
            status: head::online(pc),
            busy: false,
            lines: vec![
                stage::Line::new(title, *ON_SURFACE).rows(2),
                head::note(body),
            ],
        }
        .show(ui, pc);

        let words = if checking {
            tr("Checking…")
        } else {
            tr("Check again")
        };
        let check = |words| {
            Act::new(Id::unique(CHECK), words)
                .icon(Icon::Refresh)
                .tone(Tone::Primary)
                .size(Size::PLAY)
        };
        let least = check(tr("Checking…"))
            .width(ui)
            .max(check(tr("Check again")).width(ui));
        let games = Act::new(Id::unique(GAMES), tr("Games")).icon(Icon::Gamepad);
        let pcs = Act::new(Id::unique(PCS), tr("Go to PCs")).icon(Icon::Monitor);
        let acts = [
            check(words).least(least).enabled(!checking),
            games.size(Size::STAGE),
            pcs.size(Size::STAGE),
        ];
        let used = rows::acts(ui, &acts, Form::of(ui.ctx()) == Form::Phone);
        for (key, first) in [(CHECK, true), (GAMES, false), (PCS, false)] {
            self.note_focus(ui, key, first);
        }
        match used {
            Some(0) => {
                self.work_check = Some(pc.id);
                commands.push(Command::Refresh(pc.id));
            }
            Some(1) => self.select_side(ui, pc.id, false, commands),
            Some(_) => self.go_destination(Screen::Hosts, commands),
            None => {}
        }
        // The web UI is a separate capability. Never infer a missing grant, or
        // offer a link the PC or the current device cannot open.
        if let Some(web_ui) = web_ui {
            self.work_web_ui(ui, pc, web_ui.ok(), commands);
        }
        details
    }

    /// Where on the PC the access is given, with the way there if this device can open it.
    fn work_web_ui(
        &mut self,
        ui: &mut Ui,
        pc: &Host,
        url: Option<String>,
        commands: &mut Vec<Command>,
    ) {
        let tight = ui.ctx().content_rect().height() < 800.0;
        let gap = if tight {
            crate::theme::plugin_metrics::gap(space::L)
        } else {
            crate::theme::plugin_metrics::gap(space::XXXL)
        };
        ui.add_space(gap);
        let width = rows::section_width(ui.available_width());
        ui.scope(|ui| {
            ui.set_max_width(width);
            let guidance = trf(
                "On {}, open Second desktop → Device access and check this device’s permissions.",
                &[&pc.display_name()],
            );
            let mut lines = vec![Line::facts(guidance)];
            let opens = crate::device::HAS_BROWSER;
            lines.extend(url.clone().filter(|_| !opens).map(Line::plain));
            rows::row(ui, tr("The PC’s web UI"), &lines, &[]);
            flush_group_run(ui.ctx());
            let Some(url) = url.filter(|_| opens) else {
                return;
            };
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            let open = Act::new(Id::unique(WEB), tr("Open in browser")).icon(Icon::Link);
            if rows::acts(ui, &[open], false).is_some() {
                commands.push(Command::OpenWebUi(url));
            }
            self.note_focus(ui, WEB, false);
        });
    }

    /// A dropped controller view, a completed check or a vanished browser link can remove the focused widget.
    /// Then the page's first action takes it, but never from a user who already moved to another one while the
    /// PC was being checked.
    fn keep_work_focus(&mut self, ui: &Ui, checking: bool, has_link: bool) {
        let lost_link = !has_link && self.focused_key.as_deref() == Some(WEB);
        let lost_control = match ui.ctx().read_response(Id::unique(CHECK)) {
            // egui retires the previous panel's focus at the end of this frame.
            None => !ui.memory(|m| m.has_focus(Id::unique(DETAILS_ID))),
            Some(check) => !check.enabled() && ui.memory(|m| m.focused().is_none()),
        };
        if !checking
            && ui.is_enabled()
            && matches!(self.dialog, Dialog::None)
            && (lost_link || lost_control)
        {
            self.focus_screen = true;
        }
    }
}

/// What it means that no session is open, and why.
fn without_session(pc: &Host) -> (&'static str, &'static str) {
    let offers_control = pc
        .native
        .capabilities
        .as_ref()
        .is_some_and(nightjar_policy::http::NativeCapabilities::offers_workstation_control)
        && pc.info.as_ref().is_some_and(|info| {
            info.capabilities
                .has(nightjar_policy::http::Feature::WorkstationControl)
        });
    if pc.native.loading {
        (
            tr("Checking second desktop availability…"),
            tr("Waiting for this PC to report its second desktop capabilities and active session."),
        )
    } else if pc.work_available() && offers_control {
        (
            tr("No active second desktop session"),
            tr("The second desktop is available on this PC and no device is connected yet."),
        )
    } else {
        (
            tr("No active second desktop session"),
            tr("This version of Nightjar can’t start a second desktop session."),
        )
    }
}
