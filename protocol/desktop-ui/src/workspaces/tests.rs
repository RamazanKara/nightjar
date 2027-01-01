//! Headless desktop workspace controls, focus, accessibility and privacy.
use super::*;
use crate::ui::design_tokens as t;
use egui::{Context, Event, Id, Key, Modifiers, PointerButton, Pos2, Rect, Vec2};

fn tap_key(key: Key) -> [Event; 2] {
    let event = |pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    [event(true), event(false)]
}

fn item(key: &str, name: &str, template: Template, apps: u32, displays: u32) -> Item {
    Item {
        key: key.into(),
        name: name.into(),
        template,
        apps,
        displays,
        autosave: false,
    }
}

fn autosave_item(key: &str, name: &str, template: Template, apps: u32, displays: u32) -> Item {
    Item {
        autosave: true,
        ..item(key, name, template, apps, displays)
    }
}

fn ready(version: &str, entries: Vec<Item>) -> View {
    View {
        version: version.into(),
        state: State::Ready,
        can_save: true,
        can_update: true,
        can_restore: true,
        entries,
    }
}

fn state_view(state: State, entries: Vec<Item>) -> View {
    View {
        version: "v1".into(),
        state,
        can_save: true,
        can_update: true,
        can_restore: true,
        entries,
    }
}

/// The choice of `template` in the form.
fn template_chip_id(template: Template) -> Id {
    let n = TEMPLATES.iter().position(|t| *t == template).unwrap();
    rows::choice_id(Id::unique(TEMPLATE_ID), n)
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect_text(shape, out)),
        _ => {}
    }
}

fn collect_placed(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(text) => out.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect_placed(shape, out)),
        _ => {}
    }
}

struct Harness {
    ctx: Context,
    panel: WorkspacePanel,
    time: f64,
    size: Vec2,
    drawn: Vec<String>,
    placed: Vec<(String, Rect)>,
    shapes: usize,
    access: Option<egui::accesskit::TreeUpdate>,
}

impl Harness {
    fn new() -> Self {
        crate::theme::own_palette();
        let ctx = Context::default();
        crate::theme::apply(&ctx);
        Self {
            ctx,
            panel: WorkspacePanel::default(),
            time: 0.0,
            size: Vec2::new(1000.0, 900.0),
            drawn: Vec::new(),
            placed: Vec::new(),
            shapes: 0,
            access: None,
        }
    }

    fn frame(&mut self, view: Option<&View>, events: Vec<Event>) -> Option<Action> {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            focused: true,
            ..Default::default()
        };
        let mut action = None;
        let mut output = self.ctx.run_ui(input, |ui| {
            action = self.panel.show(ui, view);
        });
        output.textures_delta.clear();
        self.access = output.platform_output.accesskit_update.clone();
        self.drawn.clear();
        self.placed.clear();
        self.shapes = output.shapes.len();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut self.drawn);
            collect_placed(&clipped.shape, &mut self.placed);
        }
        action
    }

    fn text(&mut self, view: &View, text: &str) -> Option<Action> {
        self.frame(Some(view), vec![Event::Text(text.into())])
    }

    fn key(&mut self, view: &View, key: Key) -> Option<Action> {
        self.frame(Some(view), tap_key(key).to_vec())
    }

    fn focus(&mut self, view: &View, id: Id) {
        self.ctx.memory_mut(|memory| memory.request_focus(id));
        let _ = self.frame(Some(view), Vec::new());
    }

    fn activate(&mut self, view: &View, id: Id) -> Option<Action> {
        let _ = self.frame(Some(view), Vec::new());
        self.focus(view, id);
        let action = self.key(view, Key::Enter);
        // An egui modal sizes itself offscreen before painting. Render the
        // next frame without input before inspecting the visible dialog.
        if self.panel.confirm.is_some() {
            assert!(self.frame(Some(view), Vec::new()).is_none());
        }
        action
    }

    fn click(&mut self, view: &View, id: Id) -> Option<Action> {
        let _ = self.frame(Some(view), Vec::new());
        let pos = self
            .ctx
            .read_response(id)
            .unwrap_or_else(|| panic!("drawn widget {id:?}"))
            .rect
            .center();
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = self.frame(Some(view), vec![Event::PointerMoved(pos)]);
        let _ = self.frame(Some(view), vec![button(true)]);
        self.frame(Some(view), vec![button(false)])
    }

    fn has_text(&self, text: &str) -> bool {
        self.drawn.iter().any(|drawn| drawn == text)
    }

    /// Opens the form for a new workspace. Its field has the focus then.
    fn add(&mut self, view: &View) {
        assert!(self.click(view, Id::unique(ADD_ID)).is_none());
        let _ = self.frame(Some(view), Vec::new());
        assert_eq!(self.focused(), Some(Id::unique(NEW_NAME_ID)));
    }

    fn focused(&self) -> Option<Id> {
        self.ctx.memory(|memory| memory.focused())
    }

    /// Opens the menu of the workspace `key`.
    fn open_menu(&mut self, view: &View, key: &str) {
        assert!(self.activate(view, row_button_id(key, "more")).is_none());
        // It is measured before it shows.
        for _ in 0..2 {
            let _ = self.frame(Some(view), Vec::new());
        }
        assert!(rows::menu_is_open(&self.ctx));
    }

    /// The entry `entry` of the menu that is open on the workspace `key`.
    fn entry(&self, key: &str, entry: &str) -> Option<Id> {
        (0..5)
            .map(|n| rows::menu_entry(row_button_id(key, "more"), n, entry))
            .find(|id| self.ctx.read_response(*id).is_some())
    }

    /// What the menu of the workspace `key` offers. Closes it again.
    fn offers(&mut self, view: &View, key: &str) -> Vec<&'static str> {
        self.open_menu(view, key);
        let entries = ["update", "autosave", "rename", "delete"];
        let offered = entries
            .into_iter()
            .filter(|entry| self.entry(key, entry).is_some())
            .collect();
        assert!(self.key(view, Key::Escape).is_none());
        let _ = self.frame(Some(view), Vec::new());
        offered
    }

    /// Uses the entry `entry` in the menu of the workspace `key`.
    fn pick(&mut self, view: &View, key: &str, entry: &str) -> Option<Action> {
        self.open_menu(view, key);
        let id = self.entry(key, entry).expect("the menu offers it");
        let action = self.click(view, id);
        let _ = self.frame(Some(view), Vec::new());
        assert!(!rows::menu_is_open(&self.ctx), "a pick closes the menu");
        action
    }
}

#[test]
fn none_clears_everything_and_draws_nothing() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    assert_eq!(h.focused(), None, "a list that appears takes no focus");
    h.add(&view);
    let _ = h.text(&view, "Secret");
    assert_eq!(h.panel.save_name, "Secret");

    let _ = h.pick(&view, "one", "rename");
    let _ = h.frame(Some(&view), Vec::new());
    assert!(h.panel.rename_key.is_some());

    let action = h.frame(None, Vec::new());
    assert!(action.is_none());
    assert!(h.panel.version.is_none());
    assert!(h.panel.save_name.is_empty());
    assert!(h.panel.rename_key.is_none());
    assert!(h.panel.rename_name.is_empty());
    assert!(h.panel.confirm.is_none());
    assert!(h.drawn.is_empty(), "nothing is drawn: {:?}", h.drawn);
    assert_eq!(h.shapes, 0, "no shapes are drawn");
    assert!(egui::TextEdit::load_state(&h.ctx, Id::unique(NEW_NAME_ID)).is_none());
    assert!(egui::TextEdit::load_state(&h.ctx, Id::unique(RENAME_NAME_ID)).is_none());

    let next = ready("v2", Vec::new());
    let _ = h.frame(Some(&next), Vec::new());
    h.add(&next);
    let _ = h.text(&next, "Other");
    assert_eq!(h.panel.save_name, "Other");
    h.panel.clear();
    assert!(h.panel.save_name.is_empty());
    assert!(h.panel.version.is_none());
}

#[test]
fn ready_shows_the_entries_with_their_facts_and_the_save_form_on_demand() {
    let mut h = Harness::new();
    let view = ready(
        "v1",
        vec![
            item("dev", "Build Lab", Template::Development, 3, 2),
            item("study", "Writing", Template::Office, 1, 4),
        ],
    );
    let _ = h.frame(Some(&view), Vec::new());

    for expected in [
        "Workspaces",
        "Save workspace",
        "Build Lab",
        "Development · 3 apps · 2 displays",
        "Writing",
        "Office · 1 app · 4 displays",
    ] {
        assert!(h.has_text(expected), "{expected:?} is drawn: {:?}", h.drawn);
    }
    assert!(!h.has_text("Workspace name"));
    h.add(&view);
    for expected in [
        "Workspace name",
        "Save workspace",
        "Development",
        "Office",
        "Creative",
        "General",
    ] {
        assert!(h.has_text(expected), "{expected:?} is drawn: {:?}", h.drawn);
    }
    assert!(h.click(&view, Id::unique(ADD_CANCEL_ID)).is_none());
    let _ = h.frame(Some(&view), Vec::new());
    assert!(!h.has_text("Workspace name"));
    assert_eq!(h.focused(), Some(Id::unique(ADD_ID)));
    assert!(!h.has_text("No saved workspaces"));

    let empty = ready("v2", Vec::new());
    let _ = h.frame(Some(&empty), Vec::new());
    assert!(h.has_text("No saved workspaces"));
}

#[test]
fn save_workspace_trims_the_name_and_uses_the_selected_template() {
    let mut h = Harness::new();
    let view = ready("v1", Vec::new());
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);

    let _ = h.text(&view, "  Build  ");
    assert_eq!(h.panel.save_name, "  Build  ");

    let _ = h.key(&view, Key::Tab);
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(template_chip_id(Template::Development))
    );
    let _ = h.key(&view, Key::Enter);
    assert!(h.panel.template == Template::Development);

    let _ = h.key(&view, Key::Tab);
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(template_chip_id(Template::Office))
    );
    let _ = h.key(&view, Key::Tab);
    let _ = h.key(&view, Key::Tab);
    let _ = h.key(&view, Key::Tab);
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(Id::unique(SAVE_ID))
    );

    let action = h
        .key(&view, Key::Enter)
        .expect("Save workspace emits an action");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Save { ref name, template } if name == "Build" && template == Template::Development
    ));
    assert!(h.panel.save_name.is_empty());
    assert!(egui::TextEdit::load_state(&h.ctx, Id::unique(NEW_NAME_ID)).is_none());
}

#[test]
fn pointer_click_saves_with_default_general_template_and_enter_submits() {
    let mut h = Harness::new();
    let view = ready("v1", Vec::new());
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    let _ = h.text(&view, "Notes");
    let action = h.click(&view, Id::unique(SAVE_ID)).expect("pointer save");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Save { ref name, template } if name == "Notes" && template == Template::General
    ));

    let next = ready("v2", Vec::new());
    let _ = h.frame(Some(&next), Vec::new());
    h.add(&next);
    let _ = h.text(&next, "Quick");
    let action = h
        .key(&next, Key::Enter)
        .expect("Enter in the name field saves");
    assert_eq!(action.version, "v2");
    assert!(matches!(
        action.action,
        Intent::Save { ref name, template } if name == "Quick" && template == Template::General
    ));
}

#[test]
fn save_requires_a_name_and_respects_can_save() {
    let mut h = Harness::new();
    let view = ready("v1", Vec::new());
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    assert!(h.activate(&view, Id::unique(SAVE_ID)).is_none());
    assert!(h.panel.save_name.is_empty());

    h.focus(&view, Id::unique(NEW_NAME_ID));
    let _ = h.text(&view, "   ");
    assert!(h.key(&view, Key::Enter).is_none());
    assert!(h.panel.save_name == "   ");

    let mut locked = ready("v2", Vec::new());
    locked.can_save = false;
    let _ = h.frame(Some(&locked), Vec::new());
    assert!(h.panel.save_name.is_empty());
    let _ = h.frame(Some(&locked), Vec::new());
    assert!(h.ctx.read_response(Id::unique(SAVE_ID)).is_none());
    assert!(
        h.ctx
            .read_response(Id::unique(ADD_ID))
            .is_some_and(|response| !response.enabled())
    );
    let _ = h.text(&locked, "Blocked");
    assert!(h.panel.save_name.is_empty());
    assert!(h.activate(&locked, Id::unique(ADD_ID)).is_none());
    assert!(!h.panel.adding);
}

#[test]
fn non_ready_states_show_their_status_and_only_emit_recovery_actions() {
    let mut loading = Harness::new();
    let view = state_view(
        State::Loading,
        vec![item("one", "Desk", Template::Office, 1, 1)],
    );
    assert!(loading.frame(Some(&view), Vec::new()).is_none());
    assert!(loading.has_text("Loading workspaces…"));
    assert!(!loading.has_text("Desk"));
    assert!(loading.ctx.read_response(Id::unique(SAVE_ID)).is_none());

    let mut saving = Harness::new();
    let view = state_view(
        State::Saving,
        vec![item("one", "Desk", Template::Office, 1, 1)],
    );
    assert!(saving.frame(Some(&view), Vec::new()).is_none());
    assert!(saving.has_text("Saving changes…"));
    assert!(!saving.has_text("Desk"));

    let mut retry = Harness::new();
    let view = state_view(State::Retry, Vec::new());
    assert!(retry.frame(Some(&view), Vec::new()).is_none());
    assert!(retry.has_text("Connection interrupted"));
    let action = retry.activate(&view, Id::unique(RETRY_ID)).expect("Retry");
    assert_eq!(action.version, "v1");
    assert!(matches!(action.action, Intent::Retry {}));

    let mut failed = Harness::new();
    let view = state_view(State::Failed, Vec::new());
    assert!(failed.frame(Some(&view), Vec::new()).is_none());
    assert!(failed.has_text("Could not sync workspaces"));
    let action = failed
        .activate(&view, Id::unique(REFRESH_ID))
        .expect("Refresh");
    assert!(matches!(action.action, Intent::Refresh {}));

    let mut conflict = Harness::new();
    let view = state_view(State::Conflict, Vec::new());
    assert!(conflict.frame(Some(&view), Vec::new()).is_none());
    assert!(conflict.has_text("Workspaces changed. Refresh to continue."));
    let action = conflict
        .activate(&view, Id::unique(REFRESH_ID))
        .expect("Refresh");
    assert!(matches!(action.action, Intent::Refresh {}));
}

#[test]
fn refresh_is_available_in_ready() {
    let mut h = Harness::new();
    let view = ready("v1", Vec::new());
    let _ = h.frame(Some(&view), Vec::new());
    let action = h.activate(&view, Id::unique(REFRESH_ID)).expect("Refresh");
    assert_eq!(action.version, "v1");
    assert!(matches!(action.action, Intent::Refresh {}));
}

#[test]
fn rename_edits_inline_saves_cancels_and_clears_egui_text_state() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    let action = h.pick(&view, "one", "rename");
    assert!(action.is_none());
    let _ = h.frame(Some(&view), Vec::new());
    assert!(h.panel.rename_key.as_deref() == Some("one"));
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(Id::unique(RENAME_NAME_ID))
    );

    for _ in 0..4 {
        let _ = h.key(&view, Key::Backspace);
    }
    let _ = h.text(&view, "  Studio  ");
    let action = h.click(&view, Id::unique(RENAME_SAVE_ID)).expect("Rename");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Rename { ref key, ref name } if key == "one" && name == "Studio"
    ));
    assert!(h.panel.rename_key.is_none());
    assert!(h.panel.rename_name.is_empty());
    assert!(egui::TextEdit::load_state(&h.ctx, Id::unique(RENAME_NAME_ID)).is_none());

    let _ = h.pick(&view, "one", "rename");
    let _ = h.frame(Some(&view), Vec::new());
    let action = h.click(&view, Id::unique(RENAME_CANCEL_ID));
    assert!(action.is_none());
    assert!(h.panel.rename_key.is_none());
    assert!(h.panel.rename_name.is_empty());
    assert!(egui::TextEdit::load_state(&h.ctx, Id::unique(RENAME_NAME_ID)).is_none());
}

#[test]
fn update_layout_confirms_with_cancel_escape_and_action() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    let _ = h.pick(&view, "one", "update");
    assert!(h.has_text("Replace the saved layout for this device?"));
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(Id::unique(CONFIRM_CANCEL_ID)),
        "Cancel is the safe default focus"
    );

    assert!(h.click(&view, Id::unique(CONFIRM_CANCEL_ID)).is_none());
    assert!(h.panel.confirm.is_none());
    let _ = h.frame(Some(&view), Vec::new());
    assert!(!h.has_text("Replace the saved layout for this device?"));

    let _ = h.pick(&view, "one", "update");
    assert!(h.has_text("Replace the saved layout for this device?"));
    assert!(h.key(&view, Key::Escape).is_none());
    assert!(h.panel.confirm.is_none());

    let _ = h.pick(&view, "one", "update");
    let action = h
        .click(&view, Id::unique(CONFIRM_ACTION_ID))
        .expect("Update layout");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Update { ref key } if key == "one"
    ));
    assert!(h.panel.confirm.is_none());
}

#[test]
fn restore_confirms_about_reopening_missing_apps() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    let _ = h.activate(&view, row_button_id("one", "restore"));
    assert!(h.has_text("Restore the layout and reopen missing apps?"));
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(Id::unique(CONFIRM_CANCEL_ID))
    );
    let action = h
        .click(&view, Id::unique(CONFIRM_ACTION_ID))
        .expect("Restore");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Restore { ref key } if key == "one"
    ));
}

#[test]
fn delete_confirms_on_all_devices() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    let _ = h.pick(&view, "one", "delete");
    assert!(h.has_text("Delete this workspace on all devices?"));
    assert!(h.has_text("Desk"));
    let action = h
        .click(&view, Id::unique(CONFIRM_ACTION_ID))
        .expect("Delete");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Delete { ref key } if key == "one"
    ));
    assert!(h.panel.confirm.is_none());
}

#[test]
fn autosave_layout_confirms_with_cancel_escape_and_action() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    h.open_menu(&view, "one");
    assert!(h.has_text("Autosave layout"));
    assert!(!h.has_text("Stop autosaving"));
    let _ = h.key(&view, Key::Escape);

    assert!(h.pick(&view, "one", "autosave").is_none());
    assert!(h.has_text("Save changes to this workspace on your device until you leave the second desktop?"));
    assert!(h.has_text("Desk"));
    assert_eq!(
        h.ctx.memory(|memory| memory.focused()),
        Some(Id::unique(CONFIRM_CANCEL_ID)),
        "Cancel is the safe default focus"
    );

    assert!(h.click(&view, Id::unique(CONFIRM_CANCEL_ID)).is_none());
    assert!(h.panel.confirm.is_none());
    let _ = h.frame(Some(&view), Vec::new());
    assert!(!h.has_text("Save changes to this workspace on your device until you leave the second desktop?"));

    assert!(h.pick(&view, "one", "autosave").is_none());
    assert!(h.has_text("Save changes to this workspace on your device until you leave the second desktop?"));
    assert!(h.key(&view, Key::Escape).is_none());
    assert!(h.panel.confirm.is_none());

    assert!(h.pick(&view, "one", "autosave").is_none());
    let action = h
        .click(&view, Id::unique(CONFIRM_ACTION_ID))
        .expect("Autosave layout");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Autosave {
            ref key,
            enabled: true
        } if key == "one"
    ));
    assert!(h.panel.confirm.is_none());
}

#[test]
fn stop_autosaving_is_immediate_without_can_update_and_only_in_ready() {
    let mut h = Harness::new();
    let mut view = ready(
        "v1",
        vec![
            autosave_item("one", "Desk", Template::Office, 2, 1),
            item("two", "Build", Template::Development, 3, 2),
        ],
    );
    view.can_update = false;
    let _ = h.frame(Some(&view), Vec::new());
    assert!(h.has_text("Autosave layout: On"));
    h.open_menu(&view, "one");
    assert!(h.has_text("Stop autosaving"));
    let _ = h.key(&view, Key::Escape);
    // What is on can always be stopped; without can_update nothing else can be started.
    assert_eq!(h.offers(&view, "one"), ["autosave", "rename", "delete"]);
    assert_eq!(h.offers(&view, "two"), ["rename", "delete"]);

    let action = h
        .pick(&view, "one", "autosave")
        .expect("Stop autosaving emits immediately");
    assert_eq!(action.version, "v1");
    assert!(matches!(
        action.action,
        Intent::Autosave {
            ref key,
            enabled: false
        } if key == "one"
    ));
    assert!(h.panel.confirm.is_none());

    let next = ready(
        "v2",
        vec![
            autosave_item("one", "Desk", Template::Office, 2, 1),
            item("two", "Build", Template::Development, 3, 2),
        ],
    );
    let _ = h.frame(Some(&next), Vec::new());
    assert!(h.pick(&next, "two", "autosave").is_none());
    let switch = h
        .click(&next, Id::unique(CONFIRM_ACTION_ID))
        .expect("Confirm autosave on another entry");
    assert_eq!(switch.version, "v2");
    assert!(matches!(
        switch.action,
        Intent::Autosave {
            ref key,
            enabled: true
        } if key == "two"
    ));

    for state in [
        State::Loading,
        State::Saving,
        State::Retry,
        State::Conflict,
        State::Failed,
    ] {
        let mut non_ready = Harness::new();
        let blocked = state_view(
            state,
            vec![autosave_item("one", "Desk", Template::Office, 1, 1)],
        );
        assert!(non_ready.frame(Some(&blocked), Vec::new()).is_none());
        assert!(!non_ready.has_text("Stop autosaving"));
        assert!(!non_ready.has_text("Autosave layout"));
        assert!(
            non_ready
                .ctx
                .read_response(row_button_id("one", "autosave"))
                .is_none()
        );
    }
}

#[test]
fn autosave_confirmation_drops_on_stale_version_state_capability_or_active_change() {
    let prompt = "Save changes to this workspace on your device until you leave the second desktop?";
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());

    // Losing can_update closes the pending confirmation even on the same version.
    assert!(h.pick(&view, "one", "autosave").is_none());
    assert!(matches!(h.panel.confirm, Some(Confirm::Autosave { .. })));
    let mut locked = view.clone();
    locked.can_update = false;
    assert!(h.frame(Some(&locked), Vec::new()).is_none());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text(prompt));
    let _ = h.frame(Some(&view), Vec::new());

    // Becoming active closes the pending enable confirmation even on the same version.
    assert!(h.pick(&view, "one", "autosave").is_none());
    assert!(matches!(h.panel.confirm, Some(Confirm::Autosave { .. })));
    let active = ready(
        "v1",
        vec![autosave_item("one", "Desk", Template::Office, 2, 1)],
    );
    assert!(h.frame(Some(&active), Vec::new()).is_none());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text(prompt));
    assert!(h.has_text("Autosave layout: On"));
    let _ = h.frame(Some(&view), Vec::new());

    // Removing the entry closes the pending confirmation.
    assert!(h.pick(&view, "one", "autosave").is_none());
    let empty = ready("v1", Vec::new());
    assert!(h.frame(Some(&empty), Vec::new()).is_none());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text(prompt));
    let _ = h.frame(Some(&view), Vec::new());

    // A version change drops the pending confirmation.
    assert!(h.pick(&view, "one", "autosave").is_none());
    let next = ready("v2", vec![item("one", "Desk", Template::Office, 2, 1)]);
    assert!(h.frame(Some(&next), Vec::new()).is_none());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text(prompt));
    let _ = h.frame(Some(&next), Vec::new());

    // Leaving Ready drops the pending confirmation.
    assert!(h.pick(&next, "one", "autosave").is_none());
    let mut saving = next.clone();
    saving.state = State::Saving;
    assert!(h.frame(Some(&saving), Vec::new()).is_none());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text(prompt));
}

#[test]
fn capabilities_withhold_their_controls() {
    let mut h = Harness::new();
    let mut view = ready("v1", vec![item("one", "Desk", Template::Office, 1, 1)]);
    view.can_save = false;
    view.can_update = false;
    view.can_restore = false;
    let _ = h.frame(Some(&view), Vec::new());
    for id in [Id::unique(ADD_ID), row_button_id("one", "restore")] {
        let response = h.ctx.read_response(id).expect("control drawn");
        assert!(
            !response.enabled(),
            "capability-disabled control must be off"
        );
    }
    let _ = h.text(&view, "Nope");
    assert!(h.panel.save_name.is_empty());
    // Creation can be unavailable at capacity or before the scene arrives.
    // The owner must still be able to rename a workspace and free a slot.
    assert_eq!(h.offers(&view, "one"), ["rename", "delete"]);
    let _ = h.pick(&view, "one", "delete");
    assert!(matches!(h.panel.confirm, Some(Confirm::Delete { .. })));

    let mut update_locked = ready("v2", vec![item("one", "Desk", Template::Office, 1, 1)]);
    update_locked.can_update = false;
    let _ = h.frame(Some(&update_locked), Vec::new());
    // Modal input capture clears at the next frame boundary.
    let _ = h.frame(Some(&update_locked), Vec::new());
    assert_eq!(h.offers(&update_locked, "one"), ["rename", "delete"]);
    assert!(
        h.ctx
            .read_response(row_button_id("one", "restore"))
            .expect("restore drawn")
            .enabled()
    );

    // An entry that is lost while the menu is open does nothing any more.
    let unlocked = ready("v2", vec![item("one", "Desk", Template::Office, 1, 1)]);
    h.open_menu(&unlocked, "one");
    let update = h.entry("one", "update").expect("the menu offers it");
    h.ctx.memory_mut(|m| m.request_focus(update));
    assert!(h.key(&update_locked, Key::Enter).is_none());
    assert!(!matches!(
        h.panel.confirm,
        Some(Confirm::Update { .. } | Confirm::Autosave { .. })
    ));
    let _ = h.key(&update_locked, Key::Escape);

    let mut restore_locked = ready("v3", vec![item("one", "Desk", Template::Office, 1, 1)]);
    restore_locked.can_restore = false;
    let _ = h.frame(Some(&restore_locked), Vec::new());
    // read_response reports the last completed widget pass. Exercise
    // activation on the actual transition before inspecting the new pass.
    h.ctx
        .memory_mut(|m| m.request_focus(row_button_id("one", "restore")));
    assert!(h.key(&restore_locked, Key::Enter).is_none());
    assert!(h.panel.confirm.is_none());
    let _ = h.frame(Some(&restore_locked), Vec::new());
    assert!(
        !h.ctx
            .read_response(row_button_id("one", "restore"))
            .expect("restore drawn")
            .enabled()
    );
    assert_eq!(
        h.offers(&restore_locked, "one"),
        ["update", "autosave", "rename", "delete"]
    );
    let _ = h.activate(&restore_locked, row_button_id("one", "restore"));
    assert!(h.panel.confirm.is_none());
}

#[test]
fn version_and_state_changes_drop_edits_confirmations_and_stale_actions() {
    let mut h = Harness::new();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 1, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    let _ = h.text(&view, "Draft");
    assert_eq!(h.panel.save_name, "Draft");

    let mut saving = view.clone();
    saving.state = State::Saving;
    assert!(h.frame(Some(&saving), Vec::new()).is_none());
    assert!(h.panel.save_name.is_empty());
    assert!(h.has_text("Saving changes…"));

    let _ = h.frame(Some(&view), Vec::new());
    let _ = h.pick(&view, "one", "delete");
    assert!(h.panel.confirm.is_some());
    assert!(h.frame(Some(&saving), Vec::new()).is_none());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text("Delete this workspace on all devices?"));

    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    let _ = h.text(&view, "Draft2");
    let _ = h.pick(&view, "one", "rename");
    let _ = h.frame(Some(&view), Vec::new());
    assert!(h.panel.rename_key.is_some());

    let mut next = view.clone();
    next.version = "v2".into();
    assert!(h.frame(Some(&next), Vec::new()).is_none());
    assert!(h.panel.save_name.is_empty());
    assert!(h.panel.rename_key.is_none());
    assert!(h.panel.rename_name.is_empty());
    assert!(h.panel.confirm.is_none());
    assert!(!h.has_text("Draft2"));
}

#[test]
fn narrow_viewport_wraps_every_control_inside_the_panel() {
    let mut h = Harness::new();
    h.size = Vec2::new(320.0, 640.0);
    let long_name = "A very long workspace name that should wrap cleanly inside a narrow Work panel without overflowing the viewport";
    let view = ready(
        "v1",
        vec![item("long-key", long_name, Template::Creative, 12, 3)],
    );
    let _ = h.frame(Some(&view), Vec::new());
    let fits = |h: &Harness, id: Id| {
        let rect = h.ctx.read_response(id).expect("control drawn").rect;
        assert!(
            rect.left() >= -0.5 && rect.right() <= h.size.x + 0.5,
            "control outside narrow panel: {rect:?}"
        );
    };
    fits(&h, Id::unique(ADD_ID));
    h.open_menu(&view, "long-key");
    for entry in ["update", "autosave", "rename", "delete"] {
        fits(&h, h.entry("long-key", entry).expect("entry drawn"));
    }
    let _ = h.key(&view, Key::Escape);
    h.add(&view);
    for id in [
        Id::unique(REFRESH_ID),
        Id::unique(NEW_NAME_ID),
        Id::unique(SAVE_ID),
        template_chip_id(Template::Development),
        template_chip_id(Template::Office),
        template_chip_id(Template::Creative),
        template_chip_id(Template::General),
        row_button_id("long-key", "restore"),
        row_button_id("long-key", "more"),
    ] {
        fits(&h, id);
    }
    for (text, rect) in &h.placed {
        assert!(
            rect.left() >= -1.0 && rect.right() <= h.size.x + 1.0,
            "{text:?} outside narrow panel: {rect:?}"
        );
    }

    let _ = h.pick(&view, "long-key", "delete");
    let _ = h.frame(Some(&view), Vec::new());
    for id in [Id::unique(CONFIRM_CANCEL_ID), Id::unique(CONFIRM_ACTION_ID)] {
        let rect = h.ctx.read_response(id).expect("modal button drawn").rect;
        assert!(
            rect.left() >= -0.5 && rect.right() <= h.size.x + 0.5,
            "modal control outside narrow panel: {rect:?}"
        );
    }
    for (text, rect) in &h.placed {
        assert!(
            rect.left() >= -1.0 && rect.right() <= h.size.x + 1.0,
            "{text:?} outside narrow modal: {rect:?}"
        );
    }

    let _ = h.key(&view, Key::Escape);
    let _ = h.frame(Some(&view), Vec::new());
    let _ = h.pick(&view, "long-key", "autosave");
    let _ = h.frame(Some(&view), Vec::new());
    for id in [Id::unique(CONFIRM_CANCEL_ID), Id::unique(CONFIRM_ACTION_ID)] {
        let rect = h.ctx.read_response(id).expect("modal button drawn").rect;
        assert!(
            rect.left() >= -0.5 && rect.right() <= h.size.x + 0.5,
            "autosave modal control outside narrow panel: {rect:?}"
        );
    }
    for (text, rect) in &h.placed {
        assert!(
            rect.left() >= -1.0 && rect.right() <= h.size.x + 1.0,
            "{text:?} outside narrow autosave modal: {rect:?}"
        );
    }
}

#[test]
fn keyboard_and_controller_directions_move_focus_inside_the_panel() {
    let mut h = Harness::new();
    h.size = Vec2::new(360.0, 640.0);
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    let name = Id::unique(NEW_NAME_ID);
    assert_eq!(h.ctx.memory(|memory| memory.focused()), Some(name));

    let _ = h.key(&view, Key::ArrowDown);
    let after_down = h.ctx.memory(|memory| memory.focused());
    assert!(
        after_down.is_some() && after_down != Some(name),
        "D-pad / arrow navigation leaves the field"
    );
    let focused = after_down.expect("a panel control took focus");
    assert!(
        h.ctx.read_response(focused).is_some(),
        "focus stays on a drawn panel control"
    );

    let _ = h.key(&view, Key::ArrowUp);
    let after_up = h.ctx.memory(|memory| memory.focused());
    assert!(
        after_up.is_some() && after_up != Some(focused),
        "D-pad / arrow navigation moves back to another control"
    );
}

#[test]
fn accessibility_names_controls_and_exposes_template_selection() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let view = ready("v1", vec![item("one", "Desk", Template::Office, 2, 1)]);
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    let tree = h.access.as_ref().expect("AccessKit update");
    let nodes: Vec<&egui::accesskit::Node> = tree.nodes.iter().map(|(_, node)| node).collect();
    fn text(node: &egui::accesskit::Node) -> Option<&str> {
        node.label().or_else(|| node.value())
    }

    assert!(nodes.iter().any(|node| text(node) == Some("Workspaces")));
    let field = nodes
        .iter()
        .find(|node| node.role() == egui::Role::TextInput)
        .expect("the name field");
    assert!(
        !field.labelled_by().is_empty(),
        "the name field is labelled by its visible Workspace name label"
    );
    assert!(nodes.iter().any(|node| {
        node.role() == egui::Role::RadioButton
            && node.label() == Some("General")
            && node.toggled() == Some(egui::accesskit::Toggled::True)
    }));
    assert!(nodes.iter().any(|node| {
        node.role() == egui::Role::RadioButton
            && node.label() == Some("Office")
            && node.toggled() == Some(egui::accesskit::Toggled::False)
    }));
    assert!(nodes.iter().any(|node| text(node) == Some("Desk")));
    assert!(
        nodes
            .iter()
            .any(|node| text(node) == Some("Office · 2 apps · 1 display"))
    );
    assert!(nodes.iter().any(|node| {
        node.role() == egui::Role::Button && node.label() == Some("Save workspace")
    }));
    assert!(
        nodes
            .iter()
            .any(|node| { node.role() == egui::Role::Button && node.label() == Some("Restore") })
    );
    assert!(
        nodes
            .iter()
            .any(|node| { node.role() == egui::Role::Button && node.label() == Some("More") })
    );
}

#[test]
fn utf8_name_limit_applies_to_button_and_enter() {
    let mut h = Harness::new();
    let view = ready("v1", Vec::new());
    let _ = h.frame(Some(&view), Vec::new());
    h.add(&view);
    h.panel.save_name = "界".repeat(43);
    let _ = h.frame(Some(&view), Vec::new());
    assert!(!h.ctx.read_response(Id::unique(SAVE_ID)).unwrap().enabled());
    assert!(h.key(&view, Key::Enter).is_none());
    assert_eq!(h.panel.save_name.len(), 129);
    h.panel.save_name = "界".repeat(42) + "ab";
    let _ = h.frame(Some(&view), Vec::new());
    let _ = h.frame(Some(&view), Vec::new());
    assert!(h.ctx.read_response(Id::unique(SAVE_ID)).unwrap().enabled());
}

#[test]
fn translated_workspaces_fit_on_a_narrow_screen() {
    use crate::strings::{Lang, with_lang};
    for lang in Lang::all() {
        with_lang(lang, || {
            let mut h = Harness::new();
            h.size = Vec2::new(320.0, 1440.0);
            let view = ready(
                "v1",
                vec![item("one", "Notes", Template::Development, 32, 16)],
            );
            let _ = h.frame(Some(&view), Vec::new());
            h.add(&view);
            for (text, rect) in &h.placed {
                assert!(
                    rect.left() >= -1.0 && rect.right() <= h.size.x + 1.0,
                    "{lang:?} {text:?} {rect:?}"
                );
            }
            for id in [
                Id::unique(REFRESH_ID),
                Id::unique(NEW_NAME_ID),
                Id::unique(SAVE_ID),
                row_button_id("one", "more"),
                row_button_id("one", "restore"),
                template_chip_id(Template::General),
            ] {
                let rect = h.ctx.read_response(id).unwrap().rect;
                assert!(
                    rect.width() >= t::SIZE_TOUCH_MIN && rect.height() >= t::SIZE_TOUCH_MIN,
                    "{lang:?} {rect:?}"
                );
            }
        });
    }
}

/// Optional CPU renders of the actual panel. Set NIGHTJAR_SHOTS and, for
/// Japanese, point NIGHTJAR_SHOTS_JA_FONT at a local Japanese typeface.
#[test]
#[ignore = "writes PNGs with fixture data to NIGHTJAR_SHOTS"]
fn workspace_panel_screenshots() {
    use crate::strings::{Lang, with_lang};
    use crate::theme::{self, Look};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        ("night", Look::Night, Lang::En, 1280, 800, 1.0),
        ("day-de", Look::Day, Lang::De, 1280, 720, 1.0),
        ("oled-ja", Look::Oled, Lang::Ja, 420, 820, 1.0),
        ("contrast", Look::HighContrast, Lang::En, 1280, 720, 3.0),
    ];
    for (name, look, lang, width, height, scale) in cases {
        let ctx = Context::default();
        theme::own_look(look);
        theme::apply(&ctx);
        theme::set_theme_look(&ctx, look, true);
        if lang == Lang::Ja {
            let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
                continue;
            };
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            ctx.set_fonts(theme::definitions(theme::SystemFonts {
                regular: Some(font.clone()),
                semibold: Some(font),
                ..Default::default()
            }));
        }
        let size = egui::vec2(width as f32, height as f32);
        let mut panel = WorkspacePanel::default();
        let view = ready(
            "1",
            vec![
                item("1", "Project Atlas", Template::Development, 4, 2),
                autosave_item("2", "Studio", Template::Creative, 2, 1),
            ],
        );
        let mut textures = egui::TexturesDelta::default();
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut output = with_lang(lang, || {
                ctx.run_ui(input, |ui| {
                    ui.painter().rect_filled(ui.max_rect(), 0.0, *NIGHT);
                    let mut area = ui.max_rect().shrink(space::L);
                    area = Rect::from_center_size(
                        area.center(),
                        Vec2::new(area.width().min(552.0), area.height()),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                        ui.label("DEMO");
                        egui::ScrollArea::vertical().show(ui, |ui| panel.show(ui, Some(&view)));
                    });
                })
            });
            textures.append(std::mem::take(&mut output.textures_delta));
            shapes = output.shapes;
        }
        let primitives = ctx.tessellate(shapes, scale);
        let mut canvas =
            crate::shot::Canvas::new((size.x * scale) as usize, (size.y * scale) as usize);
        canvas.update_textures(&textures);
        canvas.paint(&primitives, scale);
        textures.clear();
        canvas.save(&dir.join(format!("workspaces-{name}.png")));
    }
}
