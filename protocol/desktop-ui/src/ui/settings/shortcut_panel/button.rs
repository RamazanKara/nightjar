//! Editing the control updates the preview, the input binding and portable layout together.
use super::*;

fn position(n: usize) -> String {
    let template = if n.is_multiple_of(2) {
        en("Row {}, left")
    } else {
        en("Row {}, right")
    };
    trf(template, &[&(n / 2 + 1)])
}

impl Editor {
    pub(super) fn action(&mut self, ui: &mut Ui, index: usize, saved: &[Shortcut]) {
        let Some(l) = self.panel.layouts.get_mut(self.editing) else {
            self.page = Page::Layouts;
            return;
        };
        if index >= l.buttons.len() {
            self.page = Page::Layouts;
            return;
        }
        let b = &mut l.buttons[index];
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
        choice(ui, en("Action"), &mut b.binding, choices);
        if let Binding::Keys(keys) = &mut b.binding {
            if !was_keys {
                self.keys = keys::chord(keys);
            }
            if field(ui, en("Keys"), &mut self.keys).changed() {
                *keys = keys::parse(&self.keys);
            }
            note_raw(
                ui,
                &trf(
                    "Enter a key or join keys with +, for example {}.",
                    &[&keys::chord(&["CTRL".into(), "SHIFT".into(), "Z".into()])],
                ),
            );
        }

        if matches!(b.binding, Binding::Group { .. }) {
            b.group.clear();
            b.press = Press::Tap;
        } else {
            let id = b.id.clone();
            for child in &mut l.buttons {
                if child.group == id {
                    child.group.clear();
                }
            }
        }
    }

    pub(super) fn edit(&mut self, ui: &mut Ui, index: usize) {
        let Some(l) = self.panel.layouts.get_mut(self.editing) else {
            self.page = Page::Layouts;
            return;
        };
        if index >= l.buttons.len() {
            self.page = Page::Layouts;
            return;
        }
        let mut groups = vec![(String::new(), tr("None").into())];
        groups.extend(
            l.buttons
                .iter()
                .filter(|b| matches!(b.binding, Binding::Group { .. }))
                .map(|b| (b.id.clone(), b.name.clone())),
        );
        let new_group = l.new_button(&format!("{} {}", tr("Group"), groups.len()));
        if let Some(group) = &new_group {
            groups.push((group.id.clone(), tr("New group").to_owned()));
        }
        let (id, pressed, old_keep_open) = (
            l.buttons[index].id.clone(),
            l.buttons[index].press,
            l.buttons[index].keep_open,
        );
        let b = &mut l.buttons[index];
        if line(ui, tr("Label"), &b.name, None, End::Value).0.clicked() {
            self.page = Page::Label(index);
        }
        let action = caption(&b.binding);
        if line(ui, tr("Action"), &action, None, End::Value)
            .0
            .clicked()
        {
            self.page = Page::Action(index);
        }
        let mut icons = vec![("".to_owned(), tr("None").into())];
        for (icon, name) in [
            ("undo", en("Undo")),
            ("redo", en("Redo")),
            ("brush", en("Brush")),
            ("eraser", en("Eraser")),
            ("hand", en("Hand")),
            ("minus", en("Brush −")),
            ("plus", en("Brush +")),
            ("dropper", en("Pick color")),
            ("line", en("Straight line")),
            ("keyboard", en("Keyboard")),
            ("mouse", en("Mouse")),
            ("group", en("Group")),
        ] {
            icons.push((icon.to_owned(), tr(name).to_owned()));
        }
        choice(ui, en("Icon"), &mut b.icon, icons);

        if let Binding::Group { close_after_press } = &mut b.binding {
            switch(ui, en("Close after one press"), close_after_press);
        } else {
            choice(ui, en("Group"), &mut b.group, groups);
            section(ui, "When pressed");
            let labels = [tr("Tap"), keys::hold_label(), tr("Toggle")];
            let current = match b.press {
                Press::Tap | Press::Repeat => 0,
                Press::Hold => 1,
                Press::Toggle => 2,
            };
            let width = ui.available_width();
            let id = ui.scope_id().with("press");
            if let Some(selected) = segments(ui, id, &labels, Some(current), Some(width)).0 {
                b.press = [Press::Tap, Press::Hold, Press::Toggle][selected];
            }
            match b.press {
                Press::Tap | Press::Repeat => {
                    if b.press == Press::Tap {
                        note(ui, en("Press and release once."));
                    }
                    ui.add_space(8.);
                    let mut repeat = b.press == Press::Repeat;
                    switch(ui, en("Repeat"), &mut repeat);
                    b.press = if repeat { Press::Repeat } else { Press::Tap };
                }
                Press::Hold => note_raw(
                    ui,
                    &trf("Keep {} down until you lift your finger.", &[&action]),
                ),
                Press::Toggle => note(ui, en("Press again to release.")),
            }
            ui.add_space(8.);
            choice(
                ui,
                en("Keep open after pressing"),
                &mut b.keep_open,
                options([
                    (KeepOpen::Panel, en("As the panel says")),
                    (KeepOpen::Close, en("Always close")),
                    (KeepOpen::Stay, en("Always stay open")),
                ]),
            );
        }
        if let Some(mut group) = new_group
            && group.id == b.group
        {
            group.binding = Binding::Group {
                close_after_press: true,
            };
            group.icon = "group".into();
            l.buttons.push(group);
        }
        if l.buttons[index].press != pressed {
            l.press_chosen(&id);
        }
        if l.buttons[index].keep_open != old_keep_open {
            l.keep_open_chosen(&id);
        }
        ui.add_space(16.);
        let ordered = l.positions(&l.buttons[index].group);
        let before = ordered.iter().position(|&i| i == index).unwrap();
        let mut to = before;
        choice(
            ui,
            en("Position"),
            &mut to,
            (0..ordered.len()).map(|n| (n, position(n))).collect(),
        );
        if to != before {
            l.move_button(index, to as isize - before as isize);
            self.page = Page::Button(ordered[to]);
            if self.root == Page::Button(index) {
                self.root = self.page;
            }
        }
        let b = &mut l.buttons[ordered[to]];
        let mut size = if b.width >= 0.15 {
            2
        } else if b.height < 0.05 {
            0
        } else {
            1
        };
        let before = size;
        choice(
            ui,
            en("Size"),
            &mut size,
            options([(0, en("Small")), (1, en("Standard")), (2, en("Large"))]),
        );
        if before != size {
            (b.width, b.height) = [(0.08, 0.045), (0.10, 0.055), (0.19, 0.07)][size];
            b.x = b.x.min(1. - b.width);
            b.y = b.y.min(1. - b.height);
        }

        page::percent(ui, en("Opacity"), &mut b.opacity);
        section(ui, "Preview");
        crate::ui::shortcut_panel::preview(ui, b);
        ui.add_space(18.);
        if danger_button(ui, "Delete").clicked() {
            l.remove_button(ordered[to]);
            if matches!(self.root, Page::Button(_)) {
                self.root = Page::Layout;
            }
            self.page = Page::Layout;
        }
    }
}
