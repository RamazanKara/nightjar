//! Shared step controls for the launcher's text field and the in-stream key picker.

use super::*;
use nightjar_policy::shortcuts::{
    MacroStep, ShortcutError,
    timed::{DEFAULT_HOLD_MS, MAX_STEPS},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    chord: String,
    hold: String,
    wait: String,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            chord: String::new(),
            hold: DEFAULT_HOLD_MS.to_string(),
            wait: "0".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MacroEditor {
    rows: Vec<Step>,
    selected: usize,
}

impl MacroEditor {
    pub fn edit(steps: &[MacroStep]) -> Self {
        Self {
            rows: steps
                .iter()
                .map(|s| Step {
                    chord: s.keys.join(" + "),
                    hold: s.hold_ms.to_string(),
                    wait: s.delay_ms.to_string(),
                })
                .collect(),
            selected: 0,
        }
    }

    fn sync(&mut self, chord: &str) {
        if self.rows.is_empty() {
            self.rows.push(Step {
                hold: nightjar_policy::shortcuts::HOLD_MS.to_string(),
                ..Step::default()
            });
        }
        self.rows[self.selected].chord = chord.into();
    }

    pub(crate) fn steps(&mut self, chord: &str) -> Result<Vec<MacroStep>, ShortcutError> {
        self.sync(chord);
        self.rows
            .iter()
            .map(|row| {
                if row.chord.trim().is_empty() {
                    return Err(ShortcutError::ChordLength);
                }
                MacroStep::from_chord(
                    &row.chord,
                    row.hold.parse().map_err(|_| ShortcutError::Timing)?,
                    row.wait.parse().map_err(|_| ShortcutError::Timing)?,
                )
            })
            .collect()
    }

    fn move_to(&mut self, to: usize) {
        self.rows.swap(self.selected, to);
        self.selected = to;
    }

    fn remove(&mut self) {
        self.rows.remove(self.selected);
        self.selected = self.selected.min(self.rows.len() - 1);
    }

    /// The caller keeps its own chord field (or key caps). Only switching steps replaces it.
    pub(crate) fn show(&mut self, ui: &mut Ui, chord: &mut String, keypad: bool) -> bool {
        self.sync(chord);
        let mut changed = false;
        let row = &mut self.rows[self.selected];
        let fields = |ui: &mut Ui| {
            changed |= duration(ui, en("Hold (ms)"), &mut row.hold, 10, 5000, keypad);
            changed |= duration(ui, en("Wait (ms)"), &mut row.wait, 0, 10000, keypad);
        };
        if ui.available_width() < 370.0 || keypad {
            ui.vertical(fields);
        } else {
            ui.horizontal(fields);
        }
        if self.rows.len() > 1 {
            let summary = self
                .rows
                .iter()
                .map(|row| {
                    let mut s = row.chord.clone();
                    if s.is_empty() {
                        s.push('…');
                    }
                    if row.hold != "40" {
                        s.push_str(&format!(" ({} ms)", row.hold));
                    }
                    if row.wait != "0" {
                        s.push_str(&format!(" → {} ms", row.wait));
                    }
                    s
                })
                .collect::<Vec<_>>()
                .join(" → ");
            ui.label(summary);
            ui.horizontal_wrapped(|ui| {
                for n in 0..self.rows.len() {
                    let label = trf("Step {}", &[&(n + 1)]);
                    let button = button(
                        ui,
                        None,
                        &label,
                        if self.selected == n {
                            Tone::Selected
                        } else {
                            Tone::Quiet
                        },
                        Size::CONTROL,
                    );
                    if button.clicked() {
                        self.selected = n;
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if self.rows.len() < MAX_STEPS && quiet_button(ui, "Add step").clicked() {
                self.rows.push(Step::default());
                self.selected = self.rows.len() - 1;
                changed = true;
            }
            if self.selected > 0 && quiet_button(ui, "Move up").clicked() {
                self.move_to(self.selected - 1);
                changed = true;
            }
            if self.selected + 1 < self.rows.len() && quiet_button(ui, "Move down").clicked() {
                self.move_to(self.selected + 1);
                changed = true;
            }
            if self.rows.len() > 1 && quiet_button(ui, "Remove step").clicked() {
                self.remove();
                changed = true;
            }
        });
        chord.clone_from(&self.rows[self.selected].chord);
        changed
    }
}

fn duration(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    min: u32,
    max: u32,
    keypad: bool,
) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        ui.set_max_width(195.0);
        ui.label(tr(label));
        ui.horizontal(|ui| {
            let less = button_at_least(ui, None, None, "−", None, Tone::Quiet, Size::CONTROL, 48.0);
            let id = Id::unique(("shortcut-duration", label));
            if let Some(typed) = numpad::take_committed(ui.ctx(), id) {
                *value = typed.to_string();
                changed = true;
            }
            let field = if keypad {
                let field = button_at_least(
                    ui,
                    Some(id),
                    None,
                    value,
                    None,
                    Tone::Quiet,
                    Size::CONTROL,
                    72.0,
                );
                if field.clicked() {
                    let current = value.parse::<u32>().unwrap_or(min).clamp(min, max);
                    numpad::open(
                        ui.ctx(),
                        id,
                        current.into(),
                        min.into(),
                        max.into(),
                        1.0,
                        false,
                    );
                }
                field
            } else {
                ui.add(
                    egui::TextEdit::singleline(value)
                        .id(id)
                        .desired_width(60.0)
                        .align(egui::Align2::LEFT_CENTER)
                        .min_size(vec2(0.0, Size::CONTROL.height))
                        .char_limit(5),
                )
            };
            name_for_readers(ui, &field, tr(label), "");
            let more = button_at_least(ui, None, None, "+", None, Tone::Quiet, Size::CONTROL, 48.0);
            for (button, delta) in [(less, -10), (more, 10)] {
                let sign = if delta > 0 { "+" } else { "−" };
                name_for_readers(ui, &button, &format!("{} {sign} 10", tr(label)), "");
                if button.clicked() {
                    *value = value
                        .parse::<u32>()
                        .unwrap_or(min)
                        .saturating_add_signed(delta)
                        .clamp(min, max)
                        .to_string();
                    changed = true;
                }
            }
            changed |= field.changed();
        });
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_and_removing_a_step_keeps_its_timing_with_its_chord() {
        let mut edit = MacroEditor::default();
        edit.sync("Ctrl + C");
        assert_eq!(edit.rows[0].hold, "100");
        edit.rows.push(Step {
            chord: "Ctrl + V".into(),
            wait: "120".into(),
            hold: "70".into(),
        });
        edit.selected = 1;
        edit.move_to(0);
        let steps = edit.steps("Ctrl + V").unwrap();
        assert_eq!((steps[0].hold_ms, steps[0].delay_ms), (70, 120));
        assert_eq!(steps[1].keys, ["CTRL", "C"]);
        edit.remove();
        assert_eq!(edit.rows[edit.selected].chord, "Ctrl + C");
        edit.rows[0].hold.clear();
        assert_eq!(edit.steps("Ctrl + C"), Err(ShortcutError::Timing));
    }
}
