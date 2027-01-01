//! Workspace manager panel for an authenticated Nightjar Work owner.
//!
//! The host policy owns authority, versions and conflict/retry states; this component only draws
//! the current [`View`] and returns at most one [`Action`] for the host to dispatch. It keeps no
//! network state, never logs or stores workspace names in egui memory, and drops every edit and
//! confirmation when the version changes, the panel is cleared, or the host leaves `Ready`.

use egui::{Context, Id, Key, Ui};
use nightjar_policy::workstation::panel::{Action, Intent, Item, State, View};
use rubylight_native_api::workspace::{Template, Workspace};

use crate::strings::tr;
use crate::theme::*;
use crate::ui::work::overview::{template_label, workspace_facts};
use crate::ui::work::rows::{self, Act, Item as Entry, Line};
use crate::ui::{Icon, Tone, group_row};

/// Opens the form for a new workspace.
const ADD_ID: &str = "nightjar-workspaces-add";
const ADD_CANCEL_ID: &str = "nightjar-workspaces-add-cancel";
const TEMPLATE_ID: &str = "nightjar-workspaces-template";
const NEW_NAME_ID: &str = "nightjar-workspaces-new-name";
const RENAME_NAME_ID: &str = "nightjar-workspaces-rename-name";
const REFRESH_ID: &str = "nightjar-workspaces-refresh";
const RETRY_ID: &str = "nightjar-workspaces-retry";
const SAVE_ID: &str = "nightjar-workspaces-save";
const RENAME_SAVE_ID: &str = "nightjar-workspaces-rename-save";
const RENAME_CANCEL_ID: &str = "nightjar-workspaces-rename-cancel";
const CONFIRM_MODAL_ID: &str = "nightjar-workspaces-confirm-modal";
const CONFIRM_ACTION_ID: &str = "nightjar-workspaces-confirm-action";
const CONFIRM_CANCEL_ID: &str = "nightjar-workspaces-confirm-cancel";

const TEMPLATES: [Template; 4] = [
    Template::Development,
    Template::Office,
    Template::Creative,
    Template::General,
];

#[derive(Clone, PartialEq, Eq)]
enum Confirm {
    Update { key: String },
    Autosave { key: String },
    Restore { key: String },
    Delete { key: String },
}

impl Confirm {
    fn key(&self) -> &str {
        match self {
            Self::Update { key }
            | Self::Autosave { key }
            | Self::Restore { key }
            | Self::Delete { key } => key,
        }
    }
}

enum ConfirmOutcome {
    Keep,
    Cancel,
    Intent(Intent),
}

/// What a workspace's menu offers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum More {
    Update,
    Autosave,
    StopAutosave,
    Rename,
    Delete,
}

/// The workspace manager for one authenticated Work owner.
pub struct WorkspacePanel {
    version: Option<String>,
    last_state: Option<State>,
    /// The form for a new workspace is open, and its field still waits for the focus.
    adding: bool,
    add_focus: bool,
    /// The person did something here, so the focus stays here when the answer comes.
    acted: bool,
    save_name: String,
    template: Template,
    rename_key: Option<String>,
    rename_name: String,
    rename_focus: bool,
    confirm: Option<Confirm>,
    confirm_focus: bool,
    focus_ready: bool,
    focus_state_action: bool,
}

impl Default for WorkspacePanel {
    fn default() -> Self {
        Self {
            version: None,
            last_state: None,
            adding: false,
            add_focus: false,
            acted: false,
            save_name: String::new(),
            template: Template::General,
            rename_key: None,
            rename_name: String::new(),
            rename_focus: false,
            confirm: None,
            confirm_focus: false,
            focus_ready: false,
            focus_state_action: false,
        }
    }
}

impl WorkspacePanel {
    /// Draws the panel for `view`, returning the action chosen this frame.
    ///
    /// `None` clears all transient state and draws nothing. A new host `version` clears edits and
    /// pending confirmations; non-`Ready` states drop edits and never emit mutations.
    pub fn show(&mut self, ui: &mut Ui, view: Option<&View>) -> Option<Action> {
        let new_name_id = Id::unique(NEW_NAME_ID);
        let rename_name_id = Id::unique(RENAME_NAME_ID);
        let Some(view) = view else {
            self.clear();
            forget_text_state(ui.ctx(), new_name_id);
            forget_text_state(ui.ctx(), rename_name_id);
            forget_focus(ui.ctx());
            return None;
        };

        let version_changed = self.version.as_deref() != Some(view.version.as_str());
        let state_changed = self.last_state != Some(view.state);
        if version_changed {
            self.reset_edits();
            self.version = Some(view.version.clone());
        }
        if state_changed {
            if view.state != State::Ready {
                self.reset_edits();
            }
            self.last_state = Some(view.state);
            self.focus_ready = view.state == State::Ready && self.acted;
            if view.state == State::Ready {
                self.focus_state_action = false;
            }
            if matches!(view.state, State::Retry | State::Conflict | State::Failed) {
                self.focus_state_action = true;
            }
        } else if version_changed {
            self.focus_ready = view.state == State::Ready && self.acted;
            if matches!(view.state, State::Retry | State::Conflict | State::Failed) {
                self.focus_state_action = true;
            }
        }

        if view.state != State::Ready {
            if self.has_edits() {
                self.reset_edits();
            }
            forget_text_state(ui.ctx(), new_name_id);
            forget_text_state(ui.ctx(), rename_name_id);
            forget_focus(ui.ctx());
        } else if version_changed {
            forget_text_state(ui.ctx(), new_name_id);
            forget_text_state(ui.ctx(), rename_name_id);
            forget_focus(ui.ctx());
        }

        let mut intent: Option<Intent> = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if view.state == State::Ready {
                self.show_ready(ui, view, &mut intent);
                self.show_confirm(ui.ctx(), view, &mut intent);
            } else {
                self.show_state(ui, view, &mut intent);
            }
        });

        if intent.is_some() {
            self.acted = true;
            self.confirm = None;
            self.confirm_focus = false;
            forget_focus(ui.ctx());
        }
        intent.map(|action| Action {
            version: view.version.clone(),
            action,
        })
    }

    /// Whether a question is open over the page.
    pub(crate) fn is_asking(&self) -> bool {
        self.confirm.is_some()
    }

    /// Clears every transient edit, confirmation, focus flag and version, so the next `show`
    /// starts fresh. Drawing no longer happens until a view is supplied.
    pub fn clear(&mut self) {
        self.version = None;
        self.last_state = None;
        self.acted = false;
        self.reset_edits();
        self.focus_ready = false;
        self.focus_state_action = false;
    }

    fn reset_edits(&mut self) {
        self.adding = false;
        self.add_focus = false;
        self.save_name.clear();
        self.template = Template::General;
        self.rename_key = None;
        self.rename_name.clear();
        self.rename_focus = false;
        self.confirm = None;
        self.confirm_focus = false;
    }

    fn has_edits(&self) -> bool {
        self.adding
            || !self.save_name.is_empty()
            || self.template != Template::General
            || self.rename_key.is_some()
            || !self.rename_name.is_empty()
            || self.confirm.is_some()
    }

    fn cancel_rename(&mut self, ctx: &Context) {
        self.rename_key = None;
        self.rename_name.clear();
        self.rename_focus = false;
        forget_text_state(ctx, Id::unique(RENAME_NAME_ID));
        forget_focus(ctx);
    }

    fn begin_rename(&mut self, ctx: &Context, item: &Item) {
        self.confirm = None;
        self.confirm_focus = false;
        self.rename_key = Some(item.key.clone());
        self.rename_name.clear();
        self.rename_name.push_str(&item.name);
        self.rename_focus = true;
        forget_text_state(ctx, Id::unique(RENAME_NAME_ID));
        forget_focus(ctx);
    }

    fn open_confirm(&mut self, ctx: &Context, confirm: Confirm) {
        self.cancel_rename(ctx);
        self.confirm = Some(confirm);
        self.confirm_focus = true;
    }

    fn begin_add(&mut self, ctx: &Context) {
        self.cancel_rename(ctx);
        self.adding = true;
        self.add_focus = true;
    }

    fn end_add(&mut self, ctx: &Context) {
        self.adding = false;
        self.add_focus = false;
        self.save_name.clear();
        self.template = Template::General;
        forget_text_state(ctx, Id::unique(NEW_NAME_ID));
        forget_focus(ctx);
    }

    fn show_ready(&mut self, ui: &mut Ui, view: &View, intent: &mut Option<Intent>) {
        if self
            .rename_key
            .as_ref()
            .is_some_and(|key| !view.entries.iter().any(|item| item.key == *key))
        {
            self.cancel_rename(ui.ctx());
        }
        if self.adding && !view.can_save {
            self.end_add(ui.ctx());
        }

        let refresh = Act::lone(Id::unique(REFRESH_ID), Icon::Refresh, tr("Refresh"));
        let add = Act::new(Id::unique(ADD_ID), tr("Save workspace")).enabled(view.can_save);
        let acts = [refresh, add];
        let shown = if self.adding { &acts[..1] } else { &acts[..] };
        match rows::heading(ui, tr("Workspaces"), shown) {
            Some(0) => *intent = Some(Intent::Refresh {}),
            Some(_) => self.begin_add(ui.ctx()),
            None => {}
        }
        if std::mem::take(&mut self.focus_ready) {
            self.acted = false;
            let id = if view.can_save { ADD_ID } else { REFRESH_ID };
            focus_if_free(ui.ctx(), Id::unique(id));
        }

        if self.adding {
            self.show_add(ui, intent);
        }
        if view.entries.is_empty() {
            rows::note_row(ui, tr("No saved workspaces"));
        }
        for item in &view.entries {
            if self.rename_key.as_deref() == Some(item.key.as_str()) {
                self.show_rename(ui, item, intent);
            } else {
                self.show_item(ui, view, item, intent);
            }
        }
    }

    /// The form for a new workspace: its name, what it is for, and Save.
    fn show_add(&mut self, ui: &mut Ui, intent: &mut Option<Intent>) {
        let id = Id::unique(NEW_NAME_ID);
        let focus = std::mem::take(&mut self.add_focus);
        let mut entered = false;
        let mut used = None;
        group_row(ui, |ui| {
            entered = name_field(ui, id, &mut self.save_name, focus);
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            let labels = TEMPLATES.map(|template| tr(template_label(template)));
            let current = TEMPLATES.iter().position(|t| *t == self.template);
            if let Some(n) = rows::choices(ui, Id::unique(TEMPLATE_ID), &labels, current) {
                self.template = TEMPLATES[n];
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            let valid = valid_draft(ui, &self.save_name);
            let acts = [
                Act::new(Id::unique(SAVE_ID), tr("Save workspace"))
                    .tone(Tone::Primary)
                    .enabled(valid),
                Act::new(Id::unique(ADD_CANCEL_ID), tr("Cancel")),
            ];
            used = rows::acts(ui, &acts, false);
        });
        if used == Some(1) {
            self.end_add(ui.ctx());
            ui.ctx()
                .memory_mut(|memory| memory.request_focus(Id::unique(ADD_ID)));
        } else if used.is_some() || entered {
            let name = self.save_name.trim();
            if Workspace::validate_name(name).is_ok() {
                if intent.is_none() {
                    *intent = Some(Intent::Save {
                        name: name.to_owned(),
                        template: self.template,
                    });
                }
                self.end_add(ui.ctx());
            }
        }
    }

    fn show_item(&mut self, ui: &mut Ui, view: &View, item: &Item, intent: &mut Option<Intent>) {
        let mut lines = vec![Line::facts(workspace_facts(
            item.template,
            item.apps,
            item.displays,
        ))];
        if item.autosave {
            let words = format!("{}: {}", tr("Autosave layout"), tr("On"));
            lines.push(Line::state(true, words));
        }
        let menu = row_button_id(&item.key, "more");
        let acts = [
            Act::new(row_button_id(&item.key, "restore"), tr("Restore")).enabled(view.can_restore),
            Act::lone(menu, Icon::Dots, tr("More")),
        ];
        let used = rows::row(ui, &item.name, &lines, &acts);

        let more = offered(view, item);
        let entries: Vec<Entry<'_>> = more.iter().map(|more| entry(*more)).collect();
        let picked = rows::menu(ui.ctx(), menu, used == Some(1), &entries).map(|n| more[n]);
        if intent.is_some() {
            return;
        }
        let key = item.key.clone();
        if used == Some(0) && view.can_restore {
            self.open_confirm(ui.ctx(), Confirm::Restore { key });
            return;
        }
        match picked {
            Some(More::Update) => self.open_confirm(ui.ctx(), Confirm::Update { key }),
            Some(More::Autosave) => self.open_confirm(ui.ctx(), Confirm::Autosave { key }),
            Some(More::StopAutosave) => {
                self.cancel_rename(ui.ctx());
                *intent = Some(Intent::Autosave {
                    key,
                    enabled: false,
                });
            }
            Some(More::Rename) => self.begin_rename(ui.ctx(), item),
            Some(More::Delete) => self.open_confirm(ui.ctx(), Confirm::Delete { key }),
            None => {}
        }
    }

    fn show_rename(&mut self, ui: &mut Ui, item: &Item, intent: &mut Option<Intent>) {
        let id = Id::unique(RENAME_NAME_ID);
        let focus = std::mem::take(&mut self.rename_focus);
        let mut entered = false;
        let mut used = None;
        group_row(ui, |ui| {
            entered = name_field(ui, id, &mut self.rename_name, focus);
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            let valid = valid_draft(ui, &self.rename_name);
            let acts = [
                Act::new(Id::unique(RENAME_SAVE_ID), tr("Save"))
                    .tone(Tone::Primary)
                    .enabled(valid),
                Act::new(Id::unique(RENAME_CANCEL_ID), tr("Cancel")),
            ];
            used = rows::acts(ui, &acts, false);
        });
        if used == Some(1) {
            self.cancel_rename(ui.ctx());
            let menu = row_button_id(&item.key, "more");
            ui.ctx().memory_mut(|memory| memory.request_focus(menu));
        } else if (used.is_some() || entered)
            && Workspace::validate_name(self.rename_name.trim()).is_ok()
        {
            if intent.is_none() {
                *intent = Some(Intent::Rename {
                    key: item.key.clone(),
                    name: self.rename_name.trim().to_owned(),
                });
            }
            self.cancel_rename(ui.ctx());
        }
    }

    fn show_confirm(&mut self, ctx: &Context, view: &View, intent: &mut Option<Intent>) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        let Some(item) = view
            .entries
            .iter()
            .find(|item| item.key.as_str() == confirm.key())
        else {
            self.confirm_focus = false;
            forget_focus(ctx);
            return;
        };
        let valid = match &confirm {
            Confirm::Update { .. } => view.can_update,
            Confirm::Autosave { .. } => view.can_update && !item.autosave,
            Confirm::Restore { .. } => view.can_restore,
            Confirm::Delete { .. } => true,
        };
        if !valid {
            self.confirm_focus = false;
            forget_focus(ctx);
            return;
        }
        let name = item.name.as_str();
        let focus_cancel = std::mem::take(&mut self.confirm_focus);
        match confirm_modal(ctx, &confirm, name, focus_cancel) {
            ConfirmOutcome::Keep => self.confirm = Some(confirm),
            ConfirmOutcome::Cancel => {
                // Back to where the question came from.
                let from = match confirm {
                    Confirm::Restore { .. } => "restore",
                    _ => "more",
                };
                let from = row_button_id(&item.key, from);
                ctx.memory_mut(|memory| memory.request_focus(from));
            }
            ConfirmOutcome::Intent(action) => {
                if intent.is_none() {
                    *intent = Some(action);
                }
            }
        }
    }

    fn show_state(&mut self, ui: &mut Ui, view: &View, intent: &mut Option<Intent>) {
        rows::heading(ui, tr("Workspaces"), &[]);
        let (message, id, words, action) = match view.state {
            State::Loading => return rows::busy_row(ui, tr("Loading workspaces…")),
            State::Saving => return rows::busy_row(ui, tr("Saving changes…")),
            State::Ready => return,
            State::Retry => (
                tr("Connection interrupted"),
                RETRY_ID,
                tr("Retry"),
                Intent::Retry {},
            ),
            State::Conflict => (
                tr("Workspaces changed. Refresh to continue."),
                REFRESH_ID,
                tr("Refresh"),
                Intent::Refresh {},
            ),
            State::Failed => (
                tr("Could not sync workspaces"),
                REFRESH_ID,
                tr("Refresh"),
                Intent::Refresh {},
            ),
        };
        let id = Id::unique(id);
        let used = rows::row(ui, message, &[], &[Act::new(id, words)]);
        if used.is_some() && intent.is_none() {
            *intent = Some(action);
        }
        if std::mem::take(&mut self.focus_state_action) {
            focus_if_free(ui.ctx(), id);
        }
    }
}

/// Gives `id` the focus that went with what stood here, but takes it from nothing the person moved on to.
fn focus_if_free(ctx: &Context, id: Id) {
    ctx.memory_mut(|memory| {
        if memory.focused().is_none() {
            memory.request_focus(id);
        }
    });
}

/// The field for a workspace's name. Answers whether Enter was pressed in it.
fn name_field(ui: &mut Ui, id: Id, name: &mut String, focus: bool) -> bool {
    // A name's bytes are counted, so it never has more characters than this.
    const MOST: usize = 128;
    let label = rows::line(ui, &Line::facts(tr("Workspace name")));
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    let editing = ui.memory(|memory| memory.has_focus(id));
    let response = rows::field(ui, id, name, "", MOST).labelled_by(label.id);
    scrub_undoer(ui.ctx(), id);
    if focus {
        response.request_focus();
        response.scroll_to_me(None);
    }
    editing && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// What can be done with a workspace now, besides restoring it.
fn offered(view: &View, item: &Item) -> Vec<More> {
    let mut more = Vec::new();
    if view.can_update {
        more.push(More::Update);
    }
    if item.autosave {
        more.push(More::StopAutosave);
    } else if view.can_update {
        more.push(More::Autosave);
    }
    more.extend([More::Rename, More::Delete]);
    more
}

fn entry(more: More) -> Entry<'static> {
    let (key, icon, words) = match more {
        More::Update => ("update", Icon::Monitor, tr("Update layout")),
        More::Autosave => ("autosave", Icon::Refresh, tr("Autosave layout")),
        More::StopAutosave => ("autosave", Icon::Stop, tr("Stop autosaving")),
        More::Rename => ("rename", Icon::Pencil, tr("Rename")),
        More::Delete => ("delete", Icon::Trash, tr("Delete")),
    };
    Entry { key, icon, words }
}

/// Whether `draft` can be a name. Says why not once something is typed.
fn valid_draft(ui: &mut Ui, draft: &str) -> bool {
    if draft.is_empty() {
        return false;
    }
    if Workspace::validate_name(draft.trim()).is_err() {
        rows::line(
            ui,
            &Line::bad(tr(
                "Use a name of up to 128 UTF-8 bytes without control characters.",
            )),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        return false;
    }
    true
}

fn forget_text_state(ctx: &Context, id: Id) {
    ctx.data_mut(|data| data.remove::<egui::widgets::text_edit::TextEditState>(id));
}

fn forget_focus(ctx: &Context) {
    ctx.memory_mut(|memory| {
        for id in [
            Id::unique(NEW_NAME_ID),
            Id::unique(RENAME_NAME_ID),
            Id::unique(CONFIRM_ACTION_ID),
            Id::unique(CONFIRM_CANCEL_ID),
        ] {
            memory.surrender_focus(id);
        }
    });
}

fn scrub_undoer(ctx: &Context, id: Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        state.clear_undoer();
        egui::TextEdit::store_state(ctx, id, state);
    }
}

fn row_button_id(key: &str, action: &'static str) -> Id {
    Id::unique(("nightjar-workspaces-row", key, action))
}

fn confirm_modal(
    ctx: &Context,
    confirm: &Confirm,
    workspace_name: &str,
    focus_cancel: bool,
) -> ConfirmOutcome {
    let question = match confirm {
        Confirm::Update { .. } => tr("Replace the saved layout for this device?"),
        Confirm::Autosave { .. } => {
            tr("Save changes to this workspace on your device until you leave the second desktop?")
        }
        Confirm::Restore { .. } => tr("Restore the layout and reopen missing apps?"),
        Confirm::Delete { .. } => tr("Delete this workspace on all devices?"),
    };
    let action_label = match confirm {
        Confirm::Update { .. } => tr("Update layout"),
        Confirm::Autosave { .. } => tr("Autosave layout"),
        Confirm::Restore { .. } => tr("Restore"),
        Confirm::Delete { .. } => tr("Delete"),
    };
    let tone = match confirm {
        Confirm::Delete { .. } => Tone::Danger,
        _ => Tone::Primary,
    };
    let mut answer = None;
    let should_close = rows::question(ctx, CONFIRM_MODAL_ID, |ui| {
        rows::asks(ui, question);
        if !workspace_name.is_empty() {
            rows::body(ui, workspace_name, *ON_SURFACE_VARIANT);
        }
        let acts = [
            Act::new(Id::unique(CONFIRM_CANCEL_ID), tr("Cancel")),
            Act::new(Id::unique(CONFIRM_ACTION_ID), action_label).tone(tone),
        ];
        answer = rows::answers(ui, &acts, focus_cancel);
    });
    if answer == Some(0) || (answer.is_none() && should_close) {
        return ConfirmOutcome::Cancel;
    }
    if answer.is_some() {
        let intent = match confirm {
            Confirm::Update { key } => Intent::Update { key: key.clone() },
            Confirm::Autosave { key } => Intent::Autosave {
                key: key.clone(),
                enabled: true,
            },
            Confirm::Restore { key } => Intent::Restore { key: key.clone() },
            Confirm::Delete { key } => Intent::Delete { key: key.clone() },
        };
        return ConfirmOutcome::Intent(intent);
    }
    ConfirmOutcome::Keep
}

#[cfg(test)]
mod tests;
