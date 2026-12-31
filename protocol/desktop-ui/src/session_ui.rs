//! Drawing of the in-stream "Session and graphics" page (see `session_page` for what it does).
//! It is drawn with the stream menu's rows (`menu_style`), so Tab, the arrow keys and a controller
//! (mapped to the arrow keys while the menu is open) reach every one of them, and the ways to end
//! the session sit apart in the error colour.

use crate::strings::{en, tr, trf};
use nightjar_policy::launch::Leaving;
use rubylight_native_api::radeon::{Kind, Value};
use rubylight_native_api::session::State as SessionState;

use crate::glyphs::Icon;
use crate::menu_style;
use crate::radeon::{Mode, Row};
use crate::session_page::{
    ExitState, Hints, HostExit, PROGRAMS_KEEP_RUNNING, Page, QuitTarget, State, exit_failure_text,
};
use crate::theme;
use crate::ui::{Face, Icon as Line, Size, Tone, button_in};

/// What the page asks the stream to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    /// Back to the stream.
    Resume,
    /// Back to the stream, then ask the host to open its own menu in it.
    HostMenu,
    /// Leave the stream; the game keeps running.
    Disconnect,
    /// Back to the stream controls.
    Back,
    /// The host ended the session or the game: leave the stream.
    Leave,
}

pub fn session_text(state: &State) -> String {
    let Some(session) = &state.session else {
        return match &state.session_error {
            Some(error) => trf("Session unknown: {}", &[error]),
            None => tr("Reading the session…").to_owned(),
        };
    };
    let phase = match session.state {
        SessionState::Idle | SessionState::Unknown => tr("No session"),
        SessionState::Preparing => tr("Preparing"),
        SessionState::Launching => tr("Launching"),
        SessionState::Streaming => tr("Streaming"),
        SessionState::Suspended => tr("Suspended"),
        SessionState::Stopping => tr("Ending"),
    };
    if session.game_running {
        trf("{}. The game is running.", &[&phase])
    } else {
        format!("{phase}.")
    }
}

fn describe(exit: HostExit, leaving: Leaving) -> &'static str {
    match exit {
        HostExit::End if leaving == Leaving::Desktop => PROGRAMS_KEEP_RUNNING,
        HostExit::End => en("Ends the stream. The game keeps running on the PC."),
        HostExit::CloseGame => en("Ends the stream and closes the game."),
        HostExit::QuitApp => en("Quits the game on the PC."),
    }
}

/// The page under its header (the caller's, with the game's line).
pub fn show(
    ui: &mut egui::Ui,
    page: &mut Page,
    lines: &[(&'static str, String)],
    hints: Hints,
    target: &QuitTarget,
    leaving: Leaving,
) -> Outcome {
    let ctx = ui.ctx().clone();
    let state = page.state_shared();
    let mut outcome = Outcome::Stay;
    let working = matches!(state.exit, ExitState::Running(_));
    if matches!(state.exit, ExitState::Done(_)) {
        return Outcome::Leave;
    }

    menu_style::note(ui, &session_text(&state));
    if let Some(error) = &state.setup_error {
        menu_style::problem(ui, error);
    }
    ui.add_space(theme::space::S);

    let mut actions = state.actions(hints, target);
    actions.retain(|entry| entry.exit.offered(leaving));
    if let Some(exit) = page.confirming {
        if !actions
            .iter()
            .any(|entry| entry.exit == exit && entry.blocked.is_none())
        {
            page.confirming = None;
            return Outcome::Stay;
        }
        menu_style::question(ui, tr(exit.confirm(leaving)));
        let width = ((ui.available_width() - menu_style::TILE_GAP) / 2.0).floor();
        ui.add_enabled_ui(!working, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = menu_style::TILE_GAP;
                let cancel =
                    menu_style::exit_button(ui, width, None, tr("Cancel"), None, Tone::Quiet);
                if ctx.memory(|m| m.focused().is_none()) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    page.confirming = None;
                }
                let label = tr(exit.label());
                if menu_style::exit_button(ui, width, None, label, None, Tone::Danger).clicked() {
                    page.confirming = None;
                    page.exit(exit);
                }
            });
        });
    } else {
        let resume = ui
            .add_enabled_ui(!working, |ui| menu_style::primary(ui, tr("Resume"), None))
            .inner;
        if ctx.memory(|m| m.focused().is_none()) {
            resume.request_focus();
        }
        if resume.clicked() {
            outcome = Outcome::Resume;
        }
        menu_style::clear_ring(ui);
        ui.add_enabled_ui(!working, |ui| {
            if state.host_menu()
                && menu_style::explained(
                    ui,
                    Icon::Screen,
                    tr("Couch menu"),
                    tr("Return to the stream and show the PC’s Couch menu."),
                    false,
                )
                .clicked()
            {
                outcome = Outcome::HostMenu;
            }
            let stays = match leaving {
                Leaving::Desktop => PROGRAMS_KEEP_RUNNING,
                _ => en("Leave the stream. The game keeps running and the session stays suspended on the PC."),
            };
            if leaving != Leaving::QuitsGame && menu_style::explained(
                ui,
                Icon::Leave,
                tr("Leave"),
                tr(stays),
                leaving == Leaving::Desktop,
            )
            .clicked()
            {
                outcome = Outcome::Disconnect;
            }
        });
        for entry in actions {
            let enabled = !working && entry.blocked.is_none();
            let detail = tr(entry.blocked.unwrap_or_else(|| describe(entry.exit, leaving)));
            let label = tr(entry.exit.label());
            if ui
                .add_enabled_ui(enabled, |ui| {
                    menu_style::explained(ui, Icon::Power, label, detail, true)
                })
                .inner
                .clicked()
            {
                page.confirming = Some(entry.exit);
            }
        }
    }
    match &state.exit {
        ExitState::Running(exit) => {
            menu_style::note(ui, &format!("{}…", tr(exit.label())));
        }
        ExitState::Failed(_, failure) => {
            menu_style::problem(ui, &exit_failure_text(failure));
        }
        ExitState::Idle | ExitState::Done(_) => {}
    }

    menu_style::caption(ui, tr("Connection"));
    for (key, value) in lines {
        crate::ui::control_center_cards::status_row(ui, tr(key), value);
    }

    if !state.radeon.hidden {
        radeon_panel(ui, page, &state);
    }

    ui.add_space(theme::space::M);
    // Escape or B on this page goes back to the controls (`menu_step` in app/session.rs), so the key sits here.
    let back = ui.add_enabled_ui(!working, |ui| {
        menu_style::back(
            ui,
            tr("Back to Control Center"),
            Some(crate::shortcuts::Key::Escape.cap().as_ref()),
        )
    });
    if back.inner.clicked() && outcome == Outcome::Stay {
        outcome = Outcome::Back;
    }
    outcome
}

fn radeon_panel(ui: &mut egui::Ui, page: &Page, state: &State) {
    menu_style::caption(ui, tr("Graphics settings"));
    let Some(panel) = &state.radeon.panel else {
        let text = match &state.radeon.load_failure {
            Some(failure) => failure.text(),
            None => tr("Reading the settings…").to_owned(),
        };
        menu_style::note(ui, &text);
        return;
    };
    if let Some(text) = panel.notice.text() {
        menu_style::note(ui, tr(text));
    }
    if let Some(message) = &panel.message {
        menu_style::note(ui, message);
    }
    if panel.gpus.iter().all(|g| g.rows.is_empty()) {
        menu_style::note(ui, tr("The PC reports no settings."));
    }
    let failure = state.radeon.write_failure.as_ref();
    for gpu in &panel.gpus {
        if gpu.rows.is_empty() {
            continue;
        }
        if panel.gpus.len() > 1 || !gpu.name.is_empty() {
            let name = if gpu.driver.is_empty() {
                gpu.name.clone()
            } else {
                trf("{} (driver {})", &[&gpu.name, &gpu.driver])
            };
            menu_style::note(ui, &name);
        }
        for row in &gpu.rows {
            draw_row(ui, page, state, row);
            if let Some(failure) = failure.filter(|f| {
                f.setting.as_deref() == Some(row.id.as_str()) && f.gpu.is_none_or(|g| g == row.gpu)
            }) {
                menu_style::problem(ui, &failure.text());
            }
        }
    }
    // A failure for a setting this panel does not list still has to be seen.
    if let Some(failure) = failure.filter(|f| {
        f.setting
            .as_deref()
            .is_none_or(|id| panel.find_on(f.gpu, id).is_none())
    }) {
        menu_style::problem(ui, &failure.text());
    }
}

fn draw_row(ui: &mut egui::Ui, page: &Page, state: &State, row: &Row) {
    use crate::ui::control_center_cards::status_row;
    let pending = state
        .radeon
        .pending
        .as_ref()
        .is_some_and(|(gpu, id)| *gpu == row.gpu && id == row.id.as_str());
    match row.mode {
        Mode::Edit => edit(ui, page, state, row, pending),
        Mode::Value => {
            status_row(ui, &row.title(), &row.value_text());
        }
        Mode::ExternalSetup => {
            status_row(ui, &row.title(), tr("Needs setup"));
        }
        Mode::Unsupported => {
            status_row(ui, &row.title(), tr("Not supported"));
        }
        Mode::Unavailable => {
            status_row(ui, &row.title(), tr("Unavailable"));
        }
    }
    if let Some(note) = row.state_note() {
        menu_style::note(ui, &note);
    }
    if pending {
        menu_style::note(ui, tr("Applying…"));
    }
    if let Some(hint) = row.restore_hint() {
        menu_style::note(ui, &hint);
    }
}

fn edit(ui: &mut egui::Ui, page: &Page, state: &State, row: &Row, pending: bool) {
    let enabled = state.can_write(row) && !pending;
    let title = row.title();
    let send = |value: Option<Value>| {
        if let Some(value) = value {
            page.write(row, value);
        }
    };
    match (row.kind, &row.value) {
        (Kind::Integer, _) => menu_style::row(ui, &title, |ui| {
            // Right to left: the last widget added sits leftmost. Screen readers would say only "plus"
            // and "minus": these name the setting.
            if step(
                ui,
                Some(Line::Plus),
                "",
                &trf("Raise {}", &[&title]),
                enabled,
            )
            .clicked()
            {
                send(row.step(1));
            }
            ui.label(
                egui::RichText::new(row.value_text())
                    .font(theme::semibold(theme::text::CONTROL))
                    .color(theme::ON_SURFACE),
            );
            if step(ui, None, "−", &trf("Lower {}", &[&title]), enabled).clicked() {
                send(row.step(-1));
            }
        }),
        (_, Some(Value::Bool(on))) => {
            let mut on = *on;
            let turned = ui
                .add_enabled_ui(enabled, |ui| {
                    menu_style::switch(ui, Icon::Sliders, &title, &mut on)
                })
                .inner;
            if turned.changed() {
                send(row.step(1));
            }
        }
        // A choice cycles to the next option, as on Android.
        _ => menu_style::row(ui, &title, |ui| {
            let next = ui.add_enabled_ui(enabled, |ui| menu_style::button(ui, &row.value_text()));
            if next.inner.clicked() {
                send(row.step(1));
            }
        }),
    }
}

/// One of the two square buttons that step a number.
fn step(
    ui: &mut egui::Ui,
    icon: Option<Line>,
    words: &str,
    said: &str,
    enabled: bool,
) -> egui::Response {
    let side = Size::CONTROL.height;
    let (id, rect) = ui.allocate_space(egui::Vec2::splat(side));
    let face = Face::new(icon, words, Tone::Quiet, Size::CONTROL).said(said);
    button_in(ui, rect, id, face, enabled)
}
