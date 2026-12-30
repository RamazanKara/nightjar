//! The pages Keyboard shortcuts and Stream hotkeys: a row for each with its keys, the change most people
//! come for as a button and the rest in the row's "…" menu ([`Launcher::row_menu`]).

use super::*;
use crate::glyphs::{self, Piece};
use crate::ui::pages::name_for_item;
use crate::ui::popover::{self, PopoverItem, PopoverLeading};
use nightjar_policy::shortcuts::{key_code, key_label};

/// An entry of a row's "…" menu.
pub(in crate::ui) struct RowAct<A> {
    pub act: A,
    pub icon: Icon,
    /// The English words (translated when drawn).
    pub words: &'static str,
    /// It can't be taken back.
    pub danger: bool,
}

impl<A> RowAct<A> {
    pub(in crate::ui) const fn new(act: A, icon: Icon, words: &'static str) -> Self {
        Self {
            act,
            icon,
            words,
            danger: false,
        }
    }

    pub(in crate::ui) const fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// The "…" button of the row about `name`, known by `id` wherever the row moves.
pub(in crate::ui) fn more_button(ui: &mut Ui, id: Id, name: &str) -> Response {
    let more = button_with(
        ui,
        Some(id),
        Some(Icon::Dots),
        "",
        None,
        Tone::Quiet,
        Size::CONTROL,
    );
    ui.ctx().accesskit_node_builder(more.id, |node| {
        node.set_label(tr("More"));
        node.set_description(name);
    });
    more
}

/// A row's controls with its "…" button at their end. It comes after them for Tab and a screen reader too,
/// also beside a row's words, where controls are placed from the end.
pub(super) fn with_more<R>(
    ui: &mut Ui,
    more: Option<impl FnOnce(&mut Ui) -> Response>,
    controls: impl FnOnce(&mut Ui) -> R,
) -> (R, Option<Response>) {
    let slot = (more.is_some() && ui.layout().prefer_right_to_left()).then(|| {
        let size = vec2(
            Size::CONTROL.width(ui, true, ""),
            design_tokens::SIZE_TOUCH_MIN,
        );
        ui.allocate_exact_size(size, Sense::hover()).0
    });
    let out = controls(ui);
    let more = more.map(|more| match slot {
        Some(slot) => {
            let across = Layout::left_to_right(Align::Center);
            more(&mut ui.new_child(UiBuilder::new().max_rect(slot).layout(across)))
        }
        None => more(ui),
    });
    (out, more)
}

impl Launcher {
    /// The menu of the "…" button `more`, which opens it. Called once the row is drawn; says what was picked.
    pub(in crate::ui) fn row_menu<A: Copy>(
        &mut self,
        ui: &Ui,
        more: &Response,
        acts: &[RowAct<A>],
    ) -> Option<A> {
        /// The least width of the menu (`popover::menu`), which ends where its button ends.
        const WIDTH: f32 = 264.0;
        let ctx = ui.ctx();
        let view = &mut self.settings_view;
        if view.row_menu_left == Some(more.id) {
            view.row_menu_left = None;
            popover::reset_focus_state(ctx, more.id);
            more.request_focus();
        }
        if more.clicked() {
            // It draws from the next frame on, so the press that opened it doesn't pick an entry too.
            view.row_menu = Some(more.id);
            popover::reset_focus_state(ctx, more.id);
            ctx.request_repaint();
            return None;
        }
        if view.row_menu != Some(more.id) {
            return None;
        }
        let items: Vec<PopoverItem> = acts
            .iter()
            .map(|act| PopoverItem {
                id: act.words.to_owned(),
                label: tr(act.words).to_owned(),
                count: None,
                selected: false,
                leading: PopoverLeading::Icon(act.icon),
            })
            .collect();
        let anchor = more
            .rect
            .with_min_x(more.rect.left().min(more.rect.right() - WIDTH));
        let danger = acts.iter().position(|act| act.danger);
        let mut open = true;
        let picked = popover::menu_with_danger(ctx, more.id, anchor, &items, danger, &mut open);
        if !open || items.is_empty() {
            view.row_menu = None;
        }
        picked.and_then(|n| acts.get(n)).map(|act| act.act)
    }

    /// A page with rows that have menus opens with none of them open.
    pub(in crate::ui) fn close_row_menu_on_arrival(&mut self) {
        if self.focus_screen {
            (
                self.settings_view.row_menu,
                self.settings_view.row_menu_left,
            ) = (None, None);
        }
    }

    pub(in crate::ui) fn shortcuts_page(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        #[derive(Clone, Copy)]
        enum Do {
            MoveUp,
            MoveDown,
            Delete,
        }
        self.close_row_menu_on_arrival();
        button_line(ui, |ui| {
            let button = primary_button(ui, "New shortcut");
            self.focus_item(&button, "new-shortcut", true);
            if button.clicked() {
                self.dialog = Dialog::Shortcut {
                    id: None,
                    name: String::new(),
                    chord: String::new(),
                    steps: Default::default(),
                    combo: None,
                    error: None,
                };
                self.focus_dialog = true;
            }
            if self.has_files() {
                if quiet_button(ui, "Import…").clicked() {
                    commands.push(Command::ImportShortcuts);
                }
                if quiet_button(ui, "Export…").clicked() {
                    commands.push(Command::ExportShortcuts);
                }
            }
        });
        ui.add_space(crate::theme::plugin_metrics::gap(space::L));
        column(ui, design_tokens::LAYOUT_SETTINGS_MAX_WIDTH, |ui| {
            if self
                .shortcuts
                .data
                .iter()
                .any(|entry| !entry.steps.is_empty())
            {
                ui.label(tr("Ctrl + Alt + Shift + 1–9 runs the first nine macros in list order. Use 0 instead to stop."));
            }
            let last = self.shortcuts.data.len().saturating_sub(1);
            let rows: Vec<(Response, Response)> = self
                .shortcuts
                .data
                .iter()
                .map(|shortcut| {
                    let id = |what: &str| Id::unique((what, &shortcut.id));
                    let (edit, more) = (id("shortcut-edit"), id("shortcut-more"));
                    let (note, keys) = if shortcut.steps.is_empty() {
                        (String::new(), caps(&shortcut.keys))
                    } else {
                        (shortcut.summary(), Vec::new())
                    };
                    keys_row(
                        ui,
                        &shortcut.name,
                        &note,
                        &keys,
                        en("Edit"),
                        edit,
                        Some(more),
                    )
                })
                .map(|(edit, more)| (edit, more.expect("asked for")))
                .collect();
            let mut chosen = None;
            for (index, (edit, more)) in rows.iter().enumerate() {
                let shortcut = self.shortcuts.data[index].clone();
                self.focus_item(edit, &format!("shortcut-edit:{}", shortcut.id), false);
                self.focus_item(more, &format!("shortcut-more:{}", shortcut.id), false);
                if edit.clicked() {
                    self.dialog = Dialog::Shortcut {
                        id: Some(shortcut.id.clone()),
                        name: shortcut.name.clone(),
                        chord: shortcut
                            .steps
                            .first()
                            .map_or(&shortcut.keys, |step| &step.keys)
                            .join(" + "),
                        steps: crate::ui::macro_editor::MacroEditor::edit(&shortcut.steps),
                        combo: self
                            .pad_shortcuts
                            .as_ref()
                            .and_then(|pads| pads.combo_of((&shortcut).into())),
                        error: None,
                    };
                    self.focus_dialog = true;
                }
                let mut acts = Vec::new();
                if index > 0 {
                    acts.push(RowAct::new(Do::MoveUp, Icon::Up, en("Move up")));
                }
                if index < last {
                    acts.push(RowAct::new(Do::MoveDown, Icon::Down, en("Move down")));
                }
                acts.push(RowAct::new(Do::Delete, Icon::Trash, en("Delete")).danger());
                if let Some(act) = self.row_menu(ui, more, &acts) {
                    chosen = Some((index, shortcut, act));
                }
            }
            let Some((index, shortcut, act)) = chosen else {
                return;
            };
            let to = match act {
                Do::MoveUp => index - 1,
                Do::MoveDown => index + 1,
                Do::Delete => {
                    self.dialog = Dialog::DeleteShortcut {
                        id: shortcut.id,
                        name: shortcut.name,
                    };
                    self.focus_dialog = true;
                    return;
                }
            };
            match self.shortcuts.move_to(&shortcut.id, to) {
                Ok(()) => commands.push(Command::SaveShortcuts),
                Err(error) => eprintln!("nightjar: could not move a shortcut: {error}"),
            }
        });
    }

    /// Settings → Controls → Stream hotkeys: each of the desktop's stream hotkeys with its chord,
    /// changed, turned off or reset here. A change applies at once, in a running stream too.
    pub(in crate::ui) fn stream_hotkeys_page(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        use crate::shortcuts::{self, Action, Chord};
        #[derive(Clone, Copy)]
        enum Do {
            Off,
            Reset,
        }
        self.close_row_menu_on_arrival();
        column(ui, design_tokens::LAYOUT_SETTINGS_MAX_WIDTH, |ui| {
            for (n, bound) in shortcuts::hotkeys().into_iter().enumerate() {
                let Some(action) = Action::from_hotkey(bound.id) else {
                    continue;
                };
                let name = tr(action.label());
                let (keys, taken) = match (&bound.keys, bound.taken) {
                    (Some(keys), _) => (glyphs::chord(Chord::of_keys(keys), false), None),
                    // A file with two actions on one chord: the earlier one has it.
                    (None, Some(other)) => {
                        let other = Action::from_hotkey(other).map_or(other, |a| tr(a.label()));
                        (Vec::new(), Some(trf("Already used by {}", &[&other])))
                    }
                    (None, None) => (vec![Piece::Word(tr("Off").to_owned())], None),
                };
                let mut acts = Vec::new();
                if bound.changed {
                    acts.push(RowAct::new(Do::Reset, Icon::Refresh, en("Reset")));
                }
                if bound.keys.is_some() {
                    acts.push(RowAct::new(Do::Off, Icon::Close, en("Off")));
                }
                let id = |what: &str| Id::unique((what, bound.id));
                let more = (!acts.is_empty()).then(|| id("hotkey-more"));
                let note = taken.as_deref().unwrap_or_default();
                let (change, more) = keys_row(
                    ui,
                    name,
                    note,
                    &keys,
                    en("Change"),
                    id("hotkey-change"),
                    more,
                );
                self.focus_item(&change, &format!("hotkey:{}", bound.id), n == 0);
                if change.clicked() {
                    self.dialog = Dialog::StreamHotkey {
                        id: bound.id,
                        error: None,
                    };
                    self.focus_dialog = true;
                }
                let Some(more) = more else {
                    continue;
                };
                self.focus_item(&more, &format!("hotkey-more:{}", bound.id), false);
                // A refusal (the last way out, a default another action has now) is said in a toast;
                // nothing changes.
                let done = match self.row_menu(ui, &more, &acts) {
                    Some(Do::Off) => shortcuts::turn_off_hotkey(bound.id),
                    Some(Do::Reset) => shortcuts::reset_hotkey(bound.id),
                    None => continue,
                };
                match done {
                    Ok(()) => commands.push(Command::SaveHotkeys),
                    Err(message) => self.toast(message),
                }
            }
        });
    }
}

/// A row of a page of shortcuts: its name with a `note` under it, its keys as caps, the button `change`
/// known by `id`, and the "…" button known by `more`.
fn keys_row(
    ui: &mut Ui,
    name: &str,
    note: &str,
    keys: &[Piece],
    change: &'static str,
    id: Id,
    more: Option<Id>,
) -> (Response, Option<Response>) {
    let mut out = None;
    group_row(ui, |ui| {
        let sharing = Sharing::of(ui, name, false);
        let words = |ui: &Ui, width: f32| {
            let mut lines = vec![WordLine::name(ui, name, width)];
            if !note.is_empty() {
                lines.push(WordLine::muted(ui, note, width));
            }
            lines
        };
        out = Some(words_and_control(ui, &sharing, words, |ui| {
            let said = if keys.is_empty() {
                name.to_owned()
            } else {
                format!("{name}, {}", glyphs::spoken(keys))
            };
            let show_keys = |ui: &mut Ui| {
                if !keys.is_empty() {
                    glyphs::show(ui, keys);
                }
            };
            let change = |ui: &mut Ui| {
                let words = tr(change);
                let button =
                    button_with(ui, Some(id), None, words, None, Tone::Quiet, Size::CONTROL);
                name_for_item(ui, &button, &said);
                button
            };
            let more = more.map(|id| move |ui: &mut Ui| more_button(ui, id, name));
            with_more(ui, more, |ui| {
                // Beside the name the first one drawn stands at the end.
                if ui.layout().prefer_right_to_left() {
                    let change = change(ui);
                    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                    show_keys(ui);
                    change
                } else {
                    show_keys(ui);
                    change(ui)
                }
            })
        }));
    });
    out.expect("the row is drawn")
}

/// A shortcut's keys as caps, by the names that stand on a keyboard, the ones held down first.
fn caps(keys: &[String]) -> Vec<Piece> {
    let held = |key: &str| {
        let code = key_code(key);
        matches!(code, Some(0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5))
    };
    let mut keys: Vec<&String> = keys.iter().collect();
    keys.sort_by_key(|key| !held(key));
    let mut pieces = Vec::new();
    for key in keys {
        if !pieces.is_empty() {
            pieces.push(Piece::Plus);
        }
        pieces.push(Piece::Key(tr(&cap(key)).to_owned()));
    }
    pieces
}

fn cap(key: &str) -> String {
    let name = match key_code(key) {
        Some(0x2C) => en("Print Screen"),
        Some(0x90) => en("Num Lock"),
        Some(0x91) => en("Scroll Lock"),
        Some(0xBA) => ";",
        Some(0xBB) => "=",
        Some(0xBC) => ",",
        Some(0xBD) => "-",
        Some(0xBE) => ".",
        Some(0xBF) => "/",
        Some(0xC0) => "`",
        Some(0xDB) => "[",
        Some(0xDC) => "\\",
        Some(0xDD) => "]",
        Some(0xDE) => "'",
        _ => return key_label(key),
    };
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_by_the_names_on_a_keyboard() {
        for (key, shown) in [
            ("CTRL", "Ctrl"),
            ("WIN", "Win"),
            ("ESC", "Esc"),
            ("SYSRQ", "Print Screen"),
            ("NUM_LOCK", "Num Lock"),
            ("LEFT_BRACKET", "["),
            ("F11", "F11"),
            ("G", "G"),
        ] {
            assert_eq!(cap(key), shown, "{key}");
        }
        let keys = ["SYSRQ".to_owned(), "WIN".to_owned()];
        assert_eq!(glyphs::spoken(&caps(&keys)), "Win+Print Screen");
    }
}
