//! Work's Applications: search, launch, pin and close approved apps, the choice between the whole
//! desktop and application windows, the workstation's own Task Manager (PID and start time verified),
//! and the Integrated Terminal behind its separate grant.

use egui::{Id, Ui};

use crate::strings::{tr, trf};
use crate::theme::{OK, OUTLINE, WARN, space};
use crate::ui::Icon;
use crate::ui::widgets::Tone;

use super::WorkUiState;
use super::dialogs::WorkDialog;
use super::model::{
    AppHandoffPolicy, AppLaunchState, WorkAppEntry, WorkHostState, WorkIntent, WorkProcessEntry,
    WorkProcessKind,
};
use super::overview::{present, presentation};
use super::rows::{self, Act, Item, Line};

pub const APP_SEARCH_ID: &str = "work-apps-search";
pub const OPEN_TERMINAL_ID: &str = "work-apps-open-terminal";
/// The choice between the whole desktop (0) and application windows (1): `rows::choice_id`.
pub const APPS_MODE_ID: &str = "work-apps-mode";

pub fn show(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    rows::columns(ui, |ui, side| {
        if side == 0 {
            show_apps(state, ui, work, intents);
        } else {
            show_processes(ui, work, intents);
            rows::section_gap(ui);
            show_terminal(ui, work, intents);
        }
    });
}

/// The menu of an app's row.
pub(crate) fn app_menu_id(app_id: u64) -> Id {
    Id::unique(("work-app-more", app_id))
}

fn show_apps(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    rows::heading(ui, tr("Approved applications"), &[]);
    let can_control = work.grants.can_control();
    let both = work.capabilities.multi_app && work.capabilities.desktop_presentation;
    if can_control && both {
        let (labels, current) = presentation(work);
        let picked = rows::choices(ui, Id::unique(APPS_MODE_ID), &labels, current);
        present(state, work, picked, intents);
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
    }
    let hint = tr("Search approved applications");
    let field = rows::field(
        ui,
        Id::unique(APP_SEARCH_ID),
        &mut state.app_search,
        hint,
        128,
    );
    crate::ui::widgets::name_for_readers(ui, &field, hint, "");
    ui.add_space(crate::theme::plugin_metrics::gap(space::M));

    let query = state.app_search.trim().to_ascii_lowercase();
    let mut found: Vec<&WorkAppEntry> = work
        .apps
        .iter()
        .filter(|app| {
            query.is_empty()
                || app.name.to_ascii_lowercase().contains(&query)
                || app.category.to_ascii_lowercase().contains(&query)
        })
        .collect();
    // Pinned apps appear first while preserving relative order.
    found.sort_by_key(|app| !app.pinned);
    if found.is_empty() {
        rows::note_row(ui, tr("No matching approved applications."));
        return;
    }
    for app in found {
        show_app(state, ui, app, work, intents);
    }
}

/// What an app's menu can do.
#[derive(Clone, Copy)]
enum More {
    Transfer,
    Close,
    Pin,
    Shortcut,
}

fn show_app(
    state: &mut WorkUiState,
    ui: &mut Ui,
    app: &WorkAppEntry,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let can_control = work.grants.can_control();
    let name = if app.name.is_empty() {
        trf("App #{}", &[&app.app_id.to_string()])
    } else {
        app.name.clone()
    };
    let (dot, state_words) = match app.state {
        AppLaunchState::Running => (*OK, tr("Running")),
        AppLaunchState::Preparing => (*WARN, tr("Starting")),
        AppLaunchState::Closed => (*OUTLINE, tr("Closed")),
        AppLaunchState::Uncertain => (*WARN, tr("Uncertain")),
    };
    let mut facts = vec![state_words];
    if !app.category.is_empty() {
        facts.push(tr(&app.category));
    }
    if app.pinned {
        facts.push(tr("Pinned"));
    }
    let mut lines = vec![Line::facts(facts.join(" · ")).dot(dot)];
    let refused = match &app.handoff {
        AppHandoffPolicy::RefusedSingleInstance { reason } => {
            lines.push(Line::bad(trf(
                "Single-instance launch refused: {}",
                &[reason],
            )));
            true
        }
        _ => false,
    };

    let mut more = Vec::new();
    let mut items = Vec::new();
    if let (true, AppHandoffPolicy::DocumentHandoff { open_on_pc, .. }) =
        (can_control, &app.handoff)
    {
        more.push(More::Transfer);
        items.push(Item {
            key: "transfer",
            icon: Icon::Link,
            words: if *open_on_pc {
                tr("Transfer from PC…")
            } else {
                tr("Transfer…")
            },
        });
    }
    if app.state == AppLaunchState::Running && can_control {
        more.push(More::Close);
        items.push(Item {
            key: "close",
            icon: Icon::Close,
            words: tr("Close window"),
        });
    }
    more.push(More::Pin);
    items.push(Item {
        key: "pin",
        icon: if app.pinned {
            Icon::StarOff
        } else {
            Icon::Star
        },
        words: if app.pinned { tr("Unpin") } else { tr("Pin") },
    });
    if app.can_create_shortcut && work.capabilities.app_shortcuts && !refused {
        more.push(More::Shortcut);
        items.push(Item {
            key: "shortcut",
            icon: Icon::Plus,
            words: tr("Create shortcut"),
        });
    }

    let launch = if matches!(app.handoff, AppHandoffPolicy::DocumentHandoff { .. }) {
        tr("New instance")
    } else {
        tr("Launch")
    };
    let menu = app_menu_id(app.app_id);
    let acts = [
        Act::new(Id::unique(("work-app-launch", app.app_id)), launch)
            .enabled(can_control && !refused),
        Act::lone(menu, Icon::Dots, tr("More")),
    ];
    let used = rows::row(ui, &name, &lines, &acts);
    if used == Some(0) {
        intents.push(WorkIntent::LaunchApp { app_id: app.app_id });
    }
    let picked = rows::menu(ui.ctx(), menu, used == Some(1), &items);
    match picked.map(|n| more[n]) {
        Some(More::Transfer) => {
            if let AppHandoffPolicy::DocumentHandoff {
                document_hint,
                affects_original,
                ..
            } = &app.handoff
            {
                state.open_dialog(WorkDialog::AppTransfer {
                    app_id: app.app_id,
                    app_name: app.name.clone(),
                    document_hint: document_hint.clone(),
                    affects_original: affects_original.clone(),
                    close_original_after_verify: false,
                });
            }
        }
        Some(More::Close) => intents.push(WorkIntent::CloseAppWindow { app_id: app.app_id }),
        Some(More::Pin) => intents.push(WorkIntent::TogglePinApp {
            app_id: app.app_id,
            pinned: !app.pinned,
        }),
        Some(More::Shortcut) => intents.push(WorkIntent::CreateAppShortcut { app_id: app.app_id }),
        None => {}
    }
}

fn show_processes(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("Task Manager"), &[]);
    if work.processes.is_empty() {
        rows::note_row(ui, tr("No apps are running on the second desktop."));
        return;
    }
    for process in &work.processes {
        show_process(ui, process, work.grants.can_control(), intents);
    }
}

fn show_process(
    ui: &mut Ui,
    process: &WorkProcessEntry,
    can_control: bool,
    intents: &mut Vec<WorkIntent>,
) {
    let pid = process.pid.to_string();
    let is_app = process.kind == WorkProcessKind::App;
    let name = if !process.label.is_empty() {
        process.label.clone()
    } else if is_app {
        trf("Second desktop app (PID {})", &[&pid])
    } else {
        trf("Second desktop process (PID {})", &[&pid])
    };
    let kind = if is_app { tr("App") } else { tr("Worker") };
    let mut facts = vec![kind.to_owned(), format!("PID {pid}")];
    facts.extend(
        process
            .cpu_pct
            .map(|cpu| format!("{cpu:.1}% {}", tr("CPU"))),
    );
    facts.extend(process.memory_mib.map(|memory| format!("{memory} MiB")));
    // Never allow terminating the pinned worker or unverified/zero PIDs.
    let terminable =
        can_control && process.can_terminate && process.pid != 0 && process.created_unix_ms != 0;
    let id = Id::unique(("work-proc-terminate", process.pid, process.created_unix_ms));
    let end = [Act::new(id, tr("End process"))
        .tone(Tone::Danger)
        .enabled(terminable)];
    let acts = if is_app { &end[..] } else { &[] };
    if rows::row(ui, &name, &[Line::facts(facts.join(" · "))], acts).is_some() {
        intents.push(WorkIntent::TerminateProcess {
            pid: process.pid,
            created_unix_ms: process.created_unix_ms,
        });
    }
}

fn show_terminal(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("Integrated Terminal"), &[]);
    // Strictly hidden unless both control and separate terminal grant are active.
    if !work.grants.can_open_terminal() {
        let reason = tr(
            "Integrated Terminal is hidden until the PC owner turns on “Integrated terminal” for this device.",
        );
        rows::row(ui, tr("Permission needed"), &[Line::facts(reason)], &[]);
        return;
    }
    let mut lines = Vec::new();
    if work.terminal.running {
        lines.push(Line::state(true, tr("Terminal running")));
    }
    let note = work.terminal.note.as_deref().filter(|s| !s.is_empty());
    lines.push(Line::facts(note.map_or_else(
        || tr("Runs on the second desktop with its own Windows account."),
        tr,
    )));
    let words = if work.terminal.running {
        tr("Focus second desktop terminal")
    } else {
        tr("Open second desktop terminal")
    };
    let open = [Act::new(Id::unique(OPEN_TERMINAL_ID), words).icon(Icon::Terminal)];
    if rows::row(ui, "", &lines, &open).is_some() {
        intents.push(WorkIntent::OpenTerminal);
    }
}
