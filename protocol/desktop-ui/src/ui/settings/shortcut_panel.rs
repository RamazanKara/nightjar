//! Changes flow back through the settings row that opened the page, preserving
//! the selected PC, game or profile. In a stream, edits stay with that session.

use super::*;
use crate::ui::shortcut_panel::keys;
use crate::ui::widgets::settings_page::{self as page, End, choice, line, switch};
mod button;
use nightjar_policy::shortcut_panel::{
    Binding, Gesture, KeepOpen, Layout, MAX_LAYOUTS, Panel, Pencil, Placement, Press,
};
use nightjar_policy::shortcuts::Shortcut;
use nightjar_policy::touch_modes::TouchMode;
use std::sync::{Arc, Mutex};

/// The product's name, the same in every language.
const PENCIL: &str = "Apple Pencil";

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Page {
    Layouts,
    Layout,
    Button(usize),
    Pencil,
    Label(usize),
    Action(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "ios"), allow(dead_code))] // files come and go on iPad only
enum Notice {
    ExportFailed,
    ImportFailed,
    ImportedUnshown(usize),
}

pub struct Editor {
    pub panel: Panel,
    applied: Panel,
    pending_save: bool,
    root: Page,
    deleting: Option<usize>,
    page: Page,
    editing: usize,
    keys: String,
    problem: Option<Notice>,
    #[cfg(target_os = "ios")]
    pending: Option<std::sync::mpsc::Receiver<Result<Option<Layout>, ()>>>,
}

pub(super) fn draw(
    ui: &mut Ui,
    settings: &mut Settings,
    rows: &mut Rows<'_>,
    saved: &[Shortcut],
    commands: &mut Vec<Command>,
) {
    let screen = rows.screen;
    // The main page already writes edits owned by its active profile on release.
    let profile_saves = rows
        .profile
        .as_ref()
        .is_some_and(|p| p.sets_quick("shortcut_panel"));
    setting_row(
        ui,
        settings,
        rows,
        &["shortcut_panel"],
        "Shortcut buttons",
        "Pin keys and mouse buttons beside the picture or open them with a gesture. Choose what Apple Pencil does.",
        |ui, s| {
            let id = ui.scope_id().with("shortcut layout editor");
            let (mut r, pencil) = ui
                .horizontal_wrapped(|ui| {
                    let edit = quiet_button(ui, "Edit");
                    let pencil = quiet_button(ui, PENCIL);
                    (edit | pencil.clone(), pencil.clicked())
                })
                .inner;
            let state = if r.clicked() {
                let panel = s
                    .shortcut_panel
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(|| Panel {
                        layouts: Layout::examples(tr),
                        ..Default::default()
                    });
                let mut editor = Editor::new(panel, None);
                if pencil {
                    editor.page = Page::Pencil;
                    editor.root = Page::Pencil;
                }
                let state = Arc::new(Mutex::new(editor));
                ui.ctx().data_mut(|d| d.insert_temp(id, Arc::clone(&state)));
                Some(state)
            } else {
                ui.ctx().data(|d| d.get_temp::<Arc<Mutex<Editor>>>(id))
            };
            if let Some(state) = state {
                let mut editor = state.lock().unwrap_or_else(|e| e.into_inner());
                let close = editor.show(ui.ctx(), saved, Some(commands));
                if let Some(panel) = editor.changed() {
                    s.shortcut_panel = Some(Box::new(panel));
                    editor.pending_save = !profile_saves;
                    r.mark_changed();
                }
                // A completed edit must survive termination while this page is still open.
                // Keep the preview live throughout a slider drag, writing only at release.
                if editor.pending_save && (close || !ui.input(|i| i.pointer.any_down())) {
                    editor.pending_save = false;
                    commands.extend(screen.save_command());
                }
                if close {
                    ui.ctx().data_mut(|d| d.remove::<Arc<Mutex<Editor>>>(id));
                }
            }
            r
        },
    );
}

fn options<T, const N: usize>(items: [(T, &'static str); N]) -> Vec<(T, String)> {
    items
        .into_iter()
        .map(|(value, label)| (value, tr(label).to_owned()))
        .collect()
}

fn field(ui: &mut Ui, label: &str, value: &mut String) -> Response {
    row(ui, label, "", |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(ui.available_width().min(275.))
                .align(egui::Align2::LEFT_CENTER)
                .char_limit(160)
                .font(regular(text::BODY)),
        )
    })
}

fn note(ui: &mut Ui, text: &str) {
    note_raw(ui, tr(text));
}

fn note_raw(ui: &mut Ui, text: &str) {
    ui.add_space(8.);
    let ink = match look() {
        Look::Night | Look::Oled => *OUTLINE,
        Look::Day | Look::HighContrast => *ON_SURFACE_VARIANT,
    };
    Frame::new()
        .inner_margin(egui::Margin::symmetric(5, 0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(regular(text::LABEL)).color(ink));
        });
}

impl Editor {
    pub fn new(panel: Panel, button: Option<usize>) -> Self {
        let mut editor = Self {
            editing: panel.selected,
            applied: panel.clone(),
            pending_save: false,
            root: Page::Layouts,
            deleting: None,
            panel,
            page: Page::Layouts,
            keys: String::new(),
            problem: None,
            #[cfg(target_os = "ios")]
            pending: None,
        };
        if let Some(i) = button {
            editor.button(i);
            editor.root = editor.page;
        }
        editor
    }

    fn button(&mut self, i: usize) {
        if let Some(b) = self
            .panel
            .layouts
            .get(self.editing)
            .and_then(|l| l.buttons.get(i))
        {
            self.keys = if let Binding::Keys(keys) = &b.binding {
                keys::chord(keys)
            } else {
                String::new()
            };
            self.page = Page::Button(i);
        }
    }

    fn valid(&self) -> bool {
        self.panel.layouts.iter().enumerate().all(|(i, l)| {
            l.valid()
                && self.panel.layouts[..i]
                    .iter()
                    .all(|prev| prev.name != l.name)
        }) && (self.panel.placement == Placement::Off || self.panel.active().is_some())
    }

    /// Incomplete chord input and duplicate names must never replace a valid layer.
    pub fn changed(&mut self) -> Option<Panel> {
        if self.applied == self.panel || !self.valid() {
            return None;
        }
        self.applied.clone_from(&self.panel);
        Some(self.applied.clone())
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        saved: &[Shortcut],
        commands: Option<&mut Vec<Command>>,
    ) -> bool {
        #[cfg(target_os = "ios")]
        self.finish_import();
        let here = self.page;
        let title = match here {
            Page::Layouts => en("Shortcut layouts"),
            Page::Layout => en("Layout"),
            Page::Button(_) => en("Edit button"),
            Page::Pencil => PENCIL,
            Page::Label(_) => en("Label"),
            Page::Action(_) => en("Action"),
        };
        let done = matches!(here, Page::Button(_) | Page::Label(_) | Page::Action(_));
        let back = page::show(
            ctx,
            Id::unique(("shortcut panel editor", here)),
            title,
            done,
            |ui| {
                match here {
                    Page::Layouts => self.layouts(ui, commands),
                    Page::Layout => self.layout(ui),
                    Page::Pencil => self.pencil(ui, saved),
                    Page::Button(i) => self.edit(ui, i),
                    Page::Label(i) => {
                        if let Some(button) = self
                            .panel
                            .layouts
                            .get_mut(self.editing)
                            .and_then(|l| l.buttons.get_mut(i))
                        {
                            field(ui, en("Label"), &mut button.name);
                        } else {
                            self.page = Page::Layouts;
                        }
                    }
                    Page::Action(i) => self.action(ui, i, saved),
                }
                if let Some(problem) = self.problem {
                    match problem {
                        Notice::ExportFailed => note(ui, en("Could not export shortcuts")),
                        Notice::ImportFailed => note(ui, en("Could not import shortcuts")),
                        Notice::ImportedUnshown(1) => note(
                            ui,
                            en(
                                "Imported. 1 button isn’t shown on this device and stays in the file.",
                            ),
                        ),
                        Notice::ImportedUnshown(n) => note_raw(
                            ui,
                            &trf(
                                "Imported. {} buttons aren’t shown on this device and stay in the file.",
                                &[&n],
                            ),
                        ),
                    }
                }
                if !self.valid() {
                    note(ui, en("Check the layout names, button labels and keys."));
                }
            },
        );
        if back {
            let reverted = if !self.valid() {
                self.panel.clone_from(&self.applied);
                true
            } else {
                false
            };
            if here == self.root {
                return true;
            }
            let layout_exists = self.editing < self.panel.layouts.len();
            self.page = match here {
                Page::Button(_) if layout_exists => Page::Layout,
                Page::Action(i) | Page::Label(i) => {
                    if self
                        .panel
                        .layouts
                        .get(self.editing)
                        .and_then(|l| l.buttons.get(i))
                        .is_some()
                    {
                        if reverted {
                            self.button(i);
                        }
                        Page::Button(i)
                    } else {
                        Page::Layouts
                    }
                }
                _ => Page::Layouts,
            };
            if !layout_exists {
                self.editing = self.panel.selected;
            }
        }
        if self.page != here {
            self.problem = None;
            self.deleting = None;
            ctx.request_repaint();
        }
        false
    }

    fn gesture(&mut self, ui: &mut Ui) {
        let p = &mut self.panel;
        let needs_gesture = p.placement == Placement::Popup
            && p.double_tap != Pencil::Popup
            && p.squeeze != Pencil::Popup;
        let touch_off = p
            .active()
            .is_some_and(|l| l.touch_mode == Some(TouchMode::Off));
        let mut gestures = options([
            (Gesture::Two, en("Two-finger tap")),
            (Gesture::Three, en("Three-finger tap")),
        ]);
        if !touch_off {
            gestures.push((Gesture::LongPress, tr("Long press").into()));
        }
        if !needs_gesture {
            gestures.insert(0, (Gesture::Off, tr("Off").into()));
        }
        if !gestures.iter().any(|(g, _)| *g == p.gesture) {
            p.gesture = if needs_gesture {
                Gesture::Three
            } else {
                Gesture::Off
            };
        }
        choice(ui, en("Pop-up gesture"), &mut p.gesture, gestures);
    }

    fn layouts(&mut self, ui: &mut Ui, mut commands: Option<&mut Vec<Command>>) {
        let p = &mut self.panel;
        let mut enabled = p.placement != Placement::Off;
        switch(ui, en("Show buttons"), &mut enabled);
        if enabled && p.layouts.is_empty() {
            p.layouts = Layout::examples(tr);
            p.selected = 0;
        }
        let mut placement = if enabled && p.placement != Placement::Off {
            p.placement
        } else if p.last_placement == Placement::Off {
            Placement::Left
        } else {
            p.last_placement
        };
        if !enabled && p.placement != Placement::Off {
            placement = p.placement;
            p.last_placement = placement;
        }
        let old = placement;
        choice(
            ui,
            en("Panel"),
            &mut placement,
            options([
                (Placement::Left, en("Pinned on the left")),
                (Placement::Right, en("Pinned on the right")),
                (Placement::Popup, en("Pop-up")),
            ]),
        );
        if old != placement {
            p.last_placement = placement;
        }
        p.placement = if enabled { placement } else { Placement::Off };
        self.gesture(ui);
        let mut close = !self.panel.stay_open;
        switch(ui, en("Close after one press"), &mut close);
        self.panel.stay_open = !close;
        section(ui, "Layouts");
        let p = &mut self.panel;
        let room = p.layouts.len() < MAX_LAYOUTS;
        let mut picked = None;
        for (i, l) in p.layouts.iter().enumerate() {
            let count = l.buttons.len() + l.gamepad.len();
            let mut description = if count == 1 {
                tr("1 button").into()
            } else {
                trf("{} buttons", &[&count])
            };
            if let Some(mode) = l.touch_mode {
                let name = if mode == TouchMode::Off {
                    tr("Touch off")
                } else {
                    tr(super::ios::touch_mode_name(mode))
                };
                description.push_str(&format!(" · {name}"));
            }
            let (r, more) = line(
                ui,
                &l.name,
                &description,
                Some(Icon::Keyboard),
                End::Menu(i == p.selected),
            );
            if r.clicked() {
                p.selected = i;
                self.deleting = None;
            }
            let mut items = vec![en("Edit")];
            if room {
                items.push(en("Duplicate"));
            }
            if commands.is_some() {
                items.push(en("Export"));
            }
            items.push(en("Delete"));
            let labels = items
                .iter()
                .map(|name| tr(name).to_owned())
                .collect::<Vec<_>>();
            if let Some(index) =
                page::menu(ui, &more.unwrap(), &labels, None, Some(labels.len() - 1))
            {
                picked = Some((i, items[index]));
            }
        }
        if let Some((i, action)) = picked {
            self.deleting = None;
            match action {
                "Edit" => {
                    self.editing = i;
                    self.page = Page::Layout;
                }
                "Duplicate" => {
                    p.duplicate(i, p.available_name(&p.layouts[i].name));
                }
                "Delete" => self.deleting = Some(i),
                "Export" =>
                {
                    #[cfg(target_os = "ios")]
                    if let Some(commands) = commands.as_deref_mut() {
                        if let Some(data) = p.layouts[i].encode() {
                            commands.push(Command::ExportShortcutLayout(data));
                        } else {
                            self.problem = Some(Notice::ExportFailed);
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        if self.deleting.is_some_and(|i| i >= p.layouts.len()) {
            self.deleting = None;
        }
        if let Some(i) = self.deleting {
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                ui.label(&p.layouts[i].name);
                if danger_button(ui, "Delete").clicked() {
                    p.layouts.remove(i);
                    p.selected = if p.selected > i {
                        p.selected - 1
                    } else {
                        p.selected.min(p.layouts.len().saturating_sub(1))
                    };
                    if p.layouts.is_empty() {
                        p.placement = Placement::Off;
                    }
                    self.deleting = None;
                }
                if quiet_button(ui, "Back").clicked() {
                    self.deleting = None;
                }
            });
            ui.add_space(8.);
        }
        if room
            && line(ui, tr("New layout"), "", Some(Icon::Plus), End::Arrow)
                .0
                .clicked()
            && p.add(Layout {
                name: p.available_name(tr("New layout")),
                touch_mode: None,
                buttons: vec![],
                gamepad: vec![],
                preserve: Default::default(),
            })
        {
            self.editing = p.selected;
            self.page = Page::Layout;
        }
        if room
            && let Some(_commands) = commands.as_mut()
            && line(
                ui,
                tr("Import layout"),
                "",
                Some(Icon::Download),
                End::Arrow,
            )
            .0
            .clicked()
        {
            #[cfg(target_os = "ios")]
            if self.pending.is_none() {
                let (tx, rx) = std::sync::mpsc::channel();
                self.pending = Some(rx);
                _commands.push(Command::ImportShortcutLayout(tx));
            }
        }
        if commands.is_some() {
            note(
                ui,
                en("Open a layout’s menu to edit, duplicate or export it."),
            );
        } else if line(ui, PENCIL, "", Some(Icon::Pencil), End::Arrow)
            .0
            .clicked()
        {
            self.page = Page::Pencil;
        }
    }

    #[cfg(any(test, target_os = "ios"))]
    fn apply_imported(&mut self, result: Result<Option<Layout>, ()>) {
        match result {
            Ok(Some(mut l)) => {
                let unshown = l.unshown_count();
                l.name = self.panel.available_name(&l.name);
                if self.panel.add(l) {
                    self.problem = (unshown > 0).then_some(Notice::ImportedUnshown(unshown));
                    return;
                }
            }
            Ok(None) => return,
            Err(()) => {}
        }
        self.problem = Some(Notice::ImportFailed);
    }

    #[cfg(target_os = "ios")]
    fn finish_import(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(rx) = &self.pending else {
            return;
        };
        let result = rx.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return;
        }
        self.pending = None;
        self.apply_imported(result.unwrap_or(Err(())));
    }

    fn layout(&mut self, ui: &mut Ui) {
        let i = self.editing;
        let Some(l) = self.panel.layouts.get_mut(i) else {
            self.page = Page::Layouts;
            return;
        };
        field(ui, en("Layout"), &mut l.name);
        let mut modes = vec![(None, tr("Default").into())];
        for mode in [
            TouchMode::Trackpad,
            TouchMode::Touchpad,
            TouchMode::Direct,
            TouchMode::LocalCursor,
            TouchMode::MultiTouch,
            TouchMode::Off,
        ] {
            modes.push((Some(mode), tr(super::ios::touch_mode_name(mode)).into()));
        }
        choice(ui, en("Touch mode"), &mut l.touch_mode, modes);
        section(ui, "Buttons");

        let mut edit = None;
        for (index, b) in l.buttons.iter().enumerate() {
            if line(ui, &b.name, &caption(&b.binding), None, End::Value)
                .0
                .clicked()
            {
                edit = Some(index);
            }
        }
        if let Some(b) = l.new_button(tr("New"))
            && line(ui, tr("Add button"), "", Some(Icon::Plus), End::Arrow)
                .0
                .clicked()
        {
            edit = Some(l.buttons.len());
            l.buttons.push(b);
        }
        if let Some(i) = edit {
            self.button(i);
        }
    }

    fn pencil(&mut self, ui: &mut Ui, saved: &[Shortcut]) {
        for (name, action) in [
            (en("Double-tap"), &mut self.panel.double_tap),
            (en("Squeeze"), &mut self.panel.squeeze),
        ] {
            let mut choices = options([
                (Pencil::RightClick, en("Right click")),
                (Pencil::Popup, en("Open shortcuts")),
                (Pencil::PencilOnly, en("Only the Pencil draws")),
                (Pencil::Off, en("Off")),
            ]);
            choices.extend(
                saved
                    .iter()
                    .map(|s| (Pencil::Shortcut(s.clone()), s.name.clone())),
            );
            if let Pencil::Shortcut(s) = action
                && !saved.contains(s)
            {
                choices.push((Pencil::Shortcut(s.clone()), s.name.clone()));
            }
            let was_popup = *action == Pencil::Popup;
            choice(ui, name, action, choices);
            if !was_popup && *action == Pencil::Popup && self.panel.placement == Placement::Off {
                if self.panel.layouts.is_empty() {
                    self.panel.layouts = Layout::examples(tr);
                    self.panel.selected = 0;
                }
                self.panel.placement = Placement::Popup;
            }
        }

        note(
            ui,
            en(
                "Choose an action for each gesture enabled in your iPad settings. Squeeze requires Apple Pencil Pro.",
            ),
        );
        section(ui, "Shortcuts");
        let mut at_pencil = !self.panel.center_popup;
        switch(ui, en("Open at the Pencil"), &mut at_pencil);
        self.panel.center_popup = !at_pencil;
        let layouts = self
            .panel
            .layouts
            .iter()
            .enumerate()
            .map(|(i, l)| (i, l.name.clone()))
            .collect();
        if !self.panel.layouts.is_empty() {
            choice(ui, en("Layout"), &mut self.panel.selected, layouts);
        }
        self.gesture(ui);
        let mut lines = vec![tr(
            "With Only the Pencil draws on, fingers work the buttons.",
        )];
        match self.panel.gesture {
            Gesture::Three => {
                lines.push(tr("Tap with three fingers together, away from the Pencil."))
            }
            Gesture::Two => lines.push(tr("Tap with two fingers together, away from the Pencil.")),
            _ => {}
        }
        lines.push(tr("Long press is off in this mode."));
        note_raw(ui, &lines.join("\n"));
    }
}

fn caption(binding: &Binding) -> String {
    match binding {
        Binding::Keys(keys) => keys::chord(keys),
        Binding::Mouse(n) => format!("{} {n}", tr("Mouse button")),
        Binding::Saved(s) => s.name.clone(),
        Binding::Scroll(1) => tr("Scroll up").into(),
        Binding::Scroll(_) => tr("Scroll down").into(),
        Binding::Group { .. } => tr("Group").into(),
    }
}

#[cfg(test)]
mod tests;
