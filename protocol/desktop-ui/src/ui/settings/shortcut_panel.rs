//! iPhone and iPad edit a draft. Saving inside the original settings row preserves
//! the normal profile, PC and game layer rules. In a stream the draft stays local.

use super::*;
use crate::ui::shortcut_panel::keys;
use crate::ui::widgets::{dialog_width, modal, row, toggle};
use nightjar_policy::shortcut_panel::{
    Binding, Button, Gesture, Layout, MAX_LAYOUTS, Panel, Pencil, Placement, Press,
};
use nightjar_policy::shortcuts::Shortcut;
use nightjar_policy::touch_modes::TouchMode;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Page {
    Layouts,
    Layout,
    Button(usize),
    Pencil,
}

pub struct Editor {
    pub panel: Panel,
    page: Page,
    editing: usize,
    keys: String,
    problem: Option<&'static str>,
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
    setting_row(
        ui,
        settings,
        rows,
        &["shortcut_panel"],
        "Shortcut buttons",
        "Pin keys and mouse buttons beside the picture or open them with a gesture. Choose what Apple Pencil does.",
        |ui, s| {
            let id = ui.scope_id().with("shortcut layout editor");
            let mut r = quiet_button(ui, "Edit");
            let state = if r.clicked() {
                let mut panel = s.shortcut_panel.as_deref().cloned().unwrap_or_default();
                if panel.layouts.is_empty() {
                    panel.layouts = Layout::examples(tr);
                }
                let state = Arc::new(Mutex::new(Editor::new(panel, None)));
                ui.ctx().data_mut(|d| d.insert_temp(id, Arc::clone(&state)));
                Some(state)
            } else {
                ui.ctx().data(|d| d.get_temp::<Arc<Mutex<Editor>>>(id))
            };
            if let Some(state) = state {
                let mut editor = state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(save) = editor.show(ui.ctx(), saved, Some(commands)) {
                    if save {
                        s.shortcut_panel = Some(Box::new(editor.panel.clone()));
                        r.mark_changed();
                    }
                    ui.ctx().data_mut(|d| d.remove::<Arc<Mutex<Editor>>>(id));
                }
            }
            r
        },
    );
}

fn choose<T: PartialEq>(ui: &mut Ui, label: &str, current: &mut T, options: Vec<(T, String)>) {
    let name = options
        .iter()
        .find(|(value, _)| current == value)
        .map_or_else(|| tr("None").to_owned(), |(_, s)| s.clone());
    row(ui, label, "", |ui| {
        Combo::from_id_salt(label)
            .width(ui.available_width().min(225.))
            .truncate()
            .selected_text(name)
            .show_ui(ui, |ui| {
                ui.spacing_mut().interact_size.y = 44.;
                for (value, caption) in options {
                    ui.selectable_value(current, value, caption);
                }
            })
            .response
    });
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
    ui.add_space(5.);
    ui.label(
        egui::RichText::new(tr(text))
            .font(regular(text::CAPTION))
            .color(*ON_SURFACE_VARIANT),
    );
    ui.add_space(5.);
}

fn closes(ui: &mut Ui, stay: &mut bool) {
    let mut close = !*stay;
    row(ui, "Close after one press", "", |ui| toggle(ui, &mut close));
    *stay = !close;
}

impl Editor {
    pub fn new(panel: Panel, button: Option<usize>) -> Self {
        let mut editor = Self {
            editing: panel.selected,
            panel,
            page: Page::Layouts,
            keys: String::new(),
            problem: None,
            #[cfg(target_os = "ios")]
            pending: None,
        };
        if let Some(i) = button {
            editor.button(i);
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

    /// The caller applies the draft only on an explicit Save.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        saved: &[Shortcut],
        commands: Option<&mut Vec<Command>>,
    ) -> Option<bool> {
        let mut answer = None;
        #[cfg(target_os = "ios")]
        self.finish_import();
        let page = self.page;
        let title = match page {
            Page::Layouts => en("Shortcut layouts"),
            Page::Layout => en("Layout"),
            Page::Button(_) => en("Edit button"),
            Page::Pencil => "Apple Pencil",
        };
        let ready = self.valid();
        modal(ctx, "shortcut panel editor", |ui| {
            let safe = crate::ui::safe_area::safe_area(ctx).inset_rect(ctx.content_rect());
            let keyboard = crate::ui::safe_area::keyboard_inset_bottom(ctx);
            dialog_width(ui, (safe.width() - 52.).clamp(170., 526.));
            ui.horizontal(|ui| {
                if page != Page::Layouts && quiet_button(ui, "Back").clicked() {
                    self.page = if matches!(page, Page::Button(_)) {
                        Page::Layout
                    } else {
                        Page::Layouts
                    };
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(tr(title)).font(semibold(text::TITLE)))
                        .wrap(),
                );
            });
            ui.add_space(8.);
            let height = (safe.height() - keyboard - 184.).max(80.);
            egui::ScrollArea::vertical()
                .id_salt(("shortcut editor", page))
                .max_height(height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.push_id(page, |ui| {
                        match page {
                            Page::Layouts => self.layouts(ui, commands),
                            Page::Layout => self.layout(ui),
                            Page::Pencil => self.pencil(ui, saved),
                            Page::Button(i) => self.edit(ui, i, saved),
                        }
                        if let Some(problem) = self.problem {
                            note(ui, problem);
                        }
                        if !ready {
                            note(ui, "Check the layout names, button labels and keys.");
                        }
                    });
                });
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                if quiet_button(ui, "Cancel").clicked() {
                    answer = Some(false);
                }
                if ui
                    .add_enabled_ui(ready, |ui| primary_button(ui, "Save"))
                    .inner
                    .clicked()
                    && self.valid()
                {
                    answer = Some(true);
                }
            });
        });
        if self.page != page {
            self.problem = None;
            ctx.request_repaint();
        }
        answer
    }

    fn layouts(&mut self, ui: &mut Ui, _commands: Option<&mut Vec<Command>>) {
        let panel = &mut self.panel;
        let was = panel.placement;
        choose(
            ui,
            "Shortcut buttons",
            &mut panel.placement,
            options([
                (Placement::Off, en("Off")),
                (Placement::Left, en("Left")),
                (Placement::Right, en("Right")),
                (Placement::Popup, en("Pop-up")),
            ]),
        );
        if was != panel.placement
            && panel.placement == Placement::Popup
            && panel.gesture == Gesture::Off
            && panel.double_tap != Pencil::Popup
            && panel.squeeze != Pencil::Popup
        {
            panel.gesture = Gesture::Three;
        }
        if panel.placement != Placement::Off {
            choose(
                ui,
                "Pop-up",
                &mut panel.gesture,
                options([
                    (Gesture::Off, en("Off")),
                    (Gesture::Two, en("Two-finger tap")),
                    (Gesture::Three, en("Three-finger tap")),
                    (Gesture::LongPress, en("Long press")),
                ]),
            );
            if panel.placement == Placement::Popup
                && panel.gesture == Gesture::Off
                && panel.double_tap != Pencil::Popup
                && panel.squeeze != Pencil::Popup
            {
                note(
                    ui,
                    "Choose a gesture or use Apple Pencil to open the pop-up.",
                );
            }
            closes(ui, &mut panel.stay_open);
        }
        row(ui, "Apple Pencil", "", |ui| {
            let r = quiet_button(ui, "Edit");
            if r.clicked() {
                self.page = Page::Pencil;
            }
            r
        });
        section(ui, "Shortcut layouts");
        if !panel.layouts.is_empty() {
            choose(
                ui,
                "Active layout",
                &mut panel.selected,
                panel
                    .layouts
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (i, l.name.clone()))
                    .collect(),
            );
        }
        let mut open = None;
        for (i, l) in panel.layouts.iter().enumerate() {
            ui.push_id(i, |ui| {
                row(
                    ui,
                    &l.name,
                    l.touch_mode.map_or("", super::ios::touch_mode_name),
                    |ui| {
                        let pick = if panel.selected == i {
                            primary_button(ui, "Edit")
                        } else {
                            quiet_button(ui, "Edit")
                        };
                        if pick.clicked() {
                            open = Some(i);
                        }
                        pick
                    },
                );
            });
        }
        if let Some(index) = open {
            self.editing = index;
            self.page = Page::Layout;
        }
        ui.add_space(8.);
        let room = panel.layouts.len() < MAX_LAYOUTS;
        ui.horizontal_wrapped(|ui| {
            if room && quiet_button(ui, "New layout").clicked() {
                let name = panel.available_name(tr("New layout"));
                if panel.add(Layout {
                    name,
                    touch_mode: None,
                    buttons: vec![],
                    gamepad: vec![],
                }) {
                    self.editing = panel.selected;
                    self.page = Page::Layout;
                }
            }
            if room
                && quiet_button(ui, "Duplicate").clicked()
                && let Some(l) = panel.active()
            {
                panel.duplicate(panel.available_name(&l.name));
            }
            #[cfg(target_os = "ios")]
            if let Some(commands) = _commands {
                if room && self.pending.is_none() && quiet_button(ui, "Import").clicked() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.pending = Some(rx);
                    commands.push(Command::ImportShortcutLayout(tx));
                }
                if quiet_button(ui, "Export").clicked() {
                    if let Some(data) = panel.active().and_then(Layout::encode) {
                        commands.push(Command::ExportShortcutLayout(data));
                    } else {
                        self.problem = Some(en("Could not export shortcuts"));
                    }
                }
            }
        });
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
        match result {
            Ok(Ok(Some(mut l))) => {
                l.name = self.panel.available_name(&l.name);
                if self.panel.add(l) {
                    self.problem = None;
                    return;
                }
            }
            Ok(Ok(None)) => return,
            _ => {}
        }
        self.problem = Some(en("Could not import shortcuts"));
    }

    fn layout(&mut self, ui: &mut Ui) {
        let i = self.editing;
        let Some(l) = self.panel.layouts.get_mut(i) else {
            self.page = Page::Layouts;
            return;
        };
        field(ui, "Layout", &mut l.name);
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
        choose(ui, "Touch mode", &mut l.touch_mode, modes);
        section(ui, "Buttons");
        let mut edit = None;
        for (index, b) in l.buttons.iter().enumerate() {
            ui.push_id(&b.id, |ui| {
                row(ui, &b.name, &caption(&b.binding), |ui| {
                    let r = quiet_button(ui, "Edit");
                    if r.clicked() {
                        edit = Some(index);
                    }
                    r
                });
            });
        }
        ui.add_space(8.);
        let mut remove = false;
        ui.horizontal_wrapped(|ui| {
            if let Some(b) = l.new_button(tr("New"))
                && quiet_button(ui, "Add button").clicked()
            {
                edit = Some(l.buttons.len());
                l.buttons.push(b);
            }
            remove = danger_button(ui, "Delete").clicked();
        });
        if let Some(index) = edit {
            self.button(index);
        }
        if remove {
            self.panel.layouts.remove(i);
            let selected = self.panel.selected;
            self.panel.selected = if selected > i {
                selected - 1
            } else {
                selected.min(self.panel.layouts.len().saturating_sub(1))
            };
            if self.panel.layouts.is_empty() {
                self.panel.placement = Placement::Off;
            }
            self.page = Page::Layouts;
        }
    }

    fn pencil(&mut self, ui: &mut Ui, saved: &[Shortcut]) {
        for (name, action) in [
            (en("Double-tap"), &mut self.panel.double_tap),
            (en("Squeeze"), &mut self.panel.squeeze),
        ] {
            let mut choices = options([
                (Pencil::RightClick, en("Right-click")),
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
            choose(ui, name, action, choices);
            if !was_popup && *action == Pencil::Popup && self.panel.placement == Placement::Off {
                self.panel.placement = Placement::Popup;
            }
        }
        note(
            ui,
            "With finger input off, fingers can still press buttons and tap together to open shortcuts. Long press needs finger input on.",
        );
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

impl Editor {
    fn edit(&mut self, ui: &mut Ui, index: usize, saved: &[Shortcut]) {
        let Some(l) = self.panel.layouts.get_mut(self.editing) else {
            return;
        };
        let mut groups = vec![(String::new(), tr("None").into())];
        groups.extend(
            l.buttons
                .iter()
                .filter(|b| matches!(b.binding, Binding::Group { .. }))
                .map(|b| (b.id.clone(), b.name.clone())),
        );
        let Some(b) = l.buttons.get_mut(index) else {
            self.page = Page::Layout;
            return;
        };
        field(ui, "Label", &mut b.name);
        let mut icons = vec![("".to_owned(), tr("None").into())];
        for (icon, name) in [
            ("undo", en("Undo")),
            ("redo", en("Redo")),
            ("brush", en("Brush")),
            ("eraser", en("Eraser")),
            ("hand", en("Pan")),
            ("dropper", en("Pick color")),
            ("line", en("Straight line")),
            ("keyboard", en("Keyboard")),
            ("mouse", en("Mouse")),
            ("group", en("Group")),
        ] {
            icons.push((icon.to_owned(), tr(name).to_owned()));
        }
        choose(ui, "Icon", &mut b.icon, icons);
        let mut choices = vec![(
            Binding::Keys(vec!["SPACE".into()]),
            tr("Key combination").into(),
        )];
        if let Binding::Keys(_) = b.binding {
            choices[0].0 = b.binding.clone();
        }
        for n in 1..=5 {
            let binding = Binding::Mouse(n);
            choices.push((binding.clone(), caption(&binding)));
        }
        choices.extend([
            (Binding::Scroll(1), tr("Scroll up").into()),
            (Binding::Scroll(-1), tr("Scroll down").into()),
        ]);
        let close = matches!(
            b.binding,
            Binding::Group {
                close_after_press: true
            }
        );
        choices.push((
            Binding::Group {
                close_after_press: close,
            },
            tr("Group").into(),
        ));
        choices.extend(
            saved
                .iter()
                .map(|s| (Binding::Saved(s.clone()), s.name.clone())),
        );
        if let Binding::Saved(s) = &b.binding
            && !saved.contains(s)
        {
            choices.push((b.binding.clone(), s.name.clone()));
        }
        let was_keys = matches!(b.binding, Binding::Keys(_));
        choose(ui, "Shortcuts", &mut b.binding, choices);
        if let Binding::Keys(keys) = &mut b.binding {
            if !was_keys {
                self.keys = keys::chord(keys);
            }
            if field(ui, "Keys", &mut self.keys).changed() {
                *keys = keys::parse(&self.keys);
            }
            note(
                ui,
                &trf(
                    "Enter a key or join keys with +, for example {}.",
                    &[&keys::chord(&["CTRL".into(), "SHIFT".into(), "Z".into()])],
                ),
            );
        }
        if let Binding::Group { close_after_press } = &mut b.binding {
            b.group.clear();
            row(ui, "Close after one press", "", |ui| {
                toggle(ui, close_after_press)
            });
        } else {
            if groups.len() > 1 {
                choose(ui, "Group", &mut b.group, groups);
            }
            choose(
                ui,
                "When pressed",
                &mut b.press,
                options([
                    (Press::Tap, en("Tap")),
                    (Press::Repeat, en("Repeat")),
                    (Press::Hold, keys::hold_label()),
                    (Press::Toggle, en("Toggle")),
                ]),
            );
        }
        let mut size = if b.width >= 0.15 {
            2
        } else if b.height < 0.05 {
            0
        } else {
            1
        };
        let before = size;
        choose(
            ui,
            "Size",
            &mut size,
            options([(0, en("Small")), (1, en("Standard")), (2, en("Large"))]),
        );
        if before != size {
            (b.width, b.height) = [(0.08, 0.045), (0.10, 0.055), (0.19, 0.07)][size];
            b.x = b.x.min(1. - b.width);
            b.y = b.y.min(1. - b.height);
        }
        row(ui, "Opacity", "", |ui| {
            ui.add(egui::Slider::new(&mut b.opacity, 10..=100).suffix("%"))
        });
        ui.add_space(8.);
        let identifier = b.id.clone();
        let was_group = groups_id(&l.buttons, index);
        ui.horizontal_wrapped(|ui| {
            for (name, step) in [(en("Move up"), -1), (en("Move down"), 1)] {
                if quiet_button(ui, name).clicked() {
                    l.move_button(index, step);
                    if let Some(i) = l.buttons.iter().position(|b| b.id == identifier) {
                        self.page = Page::Button(i);
                    }
                }
            }
            if danger_button(ui, "Delete").clicked() {
                l.remove_button(index);
                self.page = Page::Layout;
            }
        });
        if let Some(id) = was_group {
            for b in &mut l.buttons {
                if b.group == id {
                    b.group.clear();
                }
            }
        }
    }
}

fn groups_id(buttons: &[Button], index: usize) -> Option<String> {
    let b = &buttons[index];
    (!matches!(b.binding, Binding::Group { .. }) && buttons.iter().any(|child| child.group == b.id))
        .then(|| b.id.clone())
}

#[cfg(test)]
mod tests;
