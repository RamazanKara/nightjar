//! Press a button on the controller, then press what it should send. Main, PC and game
//! mappings share one editor. Only the chosen stick or trigger shows its axis choices.

use super::controller_studio::{self, Point, StudioLayout};
use super::*;
use crate::controller_layers::ControlLayer;
use crate::gamepad_types::{AXIS_NAMES, BUTTON_MAP, Mapping};
use crate::pads_view::{PadEntry, PadsView};
use nightjar_policy::controller::map_layers::Target;

/// Rows whose label says it all: the list beside each names what it is set to.
const NO_HINT: &str = "";

/// Share, the paddles and the touchpad: the buttons that do nothing on this page, so that pressing
/// one can find its row.
const FINDS: std::ops::RangeInclusive<usize> = 15..=20;

/// What the editor changes.
pub(super) enum Remaps<'a> {
    Main(&'a mut Mapping),
    Scope {
        layer: &'a mut ControlLayer,
        /// What the controls the layer leaves alone do.
        inherited: &'a Mapping,
        /// The PC's remaps under a game's.
        pc: Option<&'a ControlLayer>,
        /// "For this PC" or "For this game".
        own: &'static str,
    },
}

fn button_name(target: Option<u32>, own: &'static str, layout: StudioLayout) -> &'static str {
    match target {
        None => tr(own),
        Some(0) => tr("Disabled"),
        Some(flag) => BUTTON_MAP
            .iter()
            .position(|b| *b == flag)
            .map_or(tr("Disabled"), |at| Point::Button(at).label(layout)),
    }
}

fn axis_name(source: i8) -> String {
    let axis = tr(AXIS_NAMES[usize::from(source.unsigned_abs().clamp(1, 6)) - 1]);
    match source {
        0 => tr("Disabled").to_owned(),
        s if s < 0 => trf("{} (inverted)", &[&axis]),
        _ => axis.to_owned(),
    }
}

/// The sources an axis can have: any stick axis for a stick's, either trigger for a trigger.
fn axis_sources(axis: usize) -> &'static [i8] {
    if axis < 4 {
        &[1, -1, 2, -2, 3, -3, 4, -4]
    } else {
        &[5, 6]
    }
}

/// The first choice of a scope's list: what the control does when nothing is set here.
fn default_label(from_pc: bool, does: &str) -> String {
    let from = if from_pc {
        tr("Set for this PC")
    } else {
        tr("From main settings")
    };
    format!("{} · {from} ({does})", tr("Use default"))
}

/// The line under a scope's row: where its value comes from, unless that is the main mapping.
fn source_line(own: Option<&'static str>, from_pc: bool) -> &'static str {
    own.unwrap_or(if from_pc {
        en("Set for this PC")
    } else {
        NO_HINT
    })
}

/// Keep the special choices (disabled, default, and the layer below) next to the selection.
fn button_row(ui: &mut Ui, remaps: &mut Remaps<'_>, i: usize, layout: StudioLayout) -> Response {
    let name = Point::Button(i).label(layout);
    let list = Combo::from_id_salt(("button-mapping", i));
    match remaps {
        Remaps::Main(mapping) => {
            let target = &mut mapping.buttons[i];
            let own = en("Use default");
            row(ui, name, NO_HINT, |ui| {
                list.selected_text(button_name(*target, own, layout))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(target, None, tr(own));
                        ui.selectable_value(target, Some(0), tr("Disabled"));
                        for (at, flag) in BUTTON_MAP.iter().enumerate() {
                            ui.selectable_value(
                                target,
                                Some(*flag),
                                Point::Button(at).label(layout),
                            );
                        }
                    })
                    .response
            })
        }
        Remaps::Scope {
            layer,
            inherited,
            pc,
            own: scope,
        } => {
            let own = en("Default button");
            let from_pc = pc.is_some_and(|pc| pc.button(i).is_some());
            let under = button_name(inherited.buttons[i], own, layout);
            let was = layer.button(i);
            let mut target = was;
            let selected = match was {
                None => under,
                Some(Target::Own) => tr(own),
                Some(Target::To(flag)) => button_name(u32::try_from(flag).ok(), own, layout),
            };
            let line = source_line(was.map(|_| *scope), from_pc);
            let response = row(ui, name, line, |ui| {
                list.selected_text(selected)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut target, None, default_label(from_pc, under));
                        ui.selectable_value(&mut target, Some(Target::Own), tr(own));
                        let off = Some(Target::To(0));
                        ui.selectable_value(&mut target, off, tr("Disabled"));
                        for (at, flag) in BUTTON_MAP.iter().enumerate() {
                            let to = Some(Target::To(i64::from(*flag)));
                            ui.selectable_value(&mut target, to, Point::Button(at).label(layout));
                        }
                    })
                    .response
            });
            if target != was {
                layer.set_button(i, target);
            }
            response
        }
    }
}

/// Just the stick or trigger selected on the picture. The stored axes are output to source.
fn axis_row(ui: &mut Ui, remaps: &mut Remaps<'_>, i: usize) -> Response {
    let name = AXIS_NAMES[i];
    let list = Combo::from_id_salt(("axis-mapping", i));
    match remaps {
        Remaps::Main(mapping) => {
            let source = &mut mapping.axes[i];
            row(ui, name, NO_HINT, |ui| {
                list.selected_text(axis_name(*source))
                    .show_ui(ui, |ui| {
                        for each in [0].iter().chain(axis_sources(i)) {
                            ui.selectable_value(source, *each, axis_name(*each));
                        }
                    })
                    .response
            })
        }
        Remaps::Scope {
            layer,
            inherited,
            pc,
            own: scope,
        } => {
            let from_pc = pc.is_some_and(|pc| pc.axis(i).is_some());
            let under = axis_name(inherited.axes[i]);
            let was = layer.axis(i);
            let mut source = was;
            let selected = was.map_or_else(|| under.clone(), axis_name);
            let line = source_line(was.map(|_| *scope), from_pc);
            let response = row(ui, name, line, |ui| {
                list.selected_text(selected)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut source, None, default_label(from_pc, &under));
                        for each in [0].iter().chain(axis_sources(i)) {
                            ui.selectable_value(&mut source, Some(*each), axis_name(*each));
                        }
                    })
                    .response
            });
            if source != was {
                layer.set_axis(i, source);
            }
            response
        }
    }
}

impl Remaps<'_> {
    /// Digital buttons send a flag. A trigger takes the travel of one of the two triggers.
    /// Pressing a different kind of control selects that control without changing the map.
    fn assign(&mut self, input: Point, output: Point) -> bool {
        match (input, output) {
            (Point::Button(i), Point::Button(to)) => {
                let flag = BUTTON_MAP[to];
                match self {
                    Self::Main(map) => map.buttons[i] = Some(flag),
                    Self::Scope { layer, .. } => layer.set_button(i, Some(Target::To(flag.into()))),
                }
            }
            (Point::Trigger(i), Point::Trigger(from)) => {
                let source = 5 + from as i8;
                match self {
                    Self::Main(map) => map.axes[4 + i] = source,
                    Self::Scope { layer, .. } => layer.set_axis(4 + i, Some(source)),
                }
            }
            _ => return false,
        }
        true
    }
}

/// After the second press the result stays visible, but a third press starts a fresh edit.
#[derive(Default)]
pub(super) enum Editor {
    #[default]
    Idle,
    Choosing(Point),
    /// Keep a completed assignment above the picture even when the options are below the fold.
    Show(Point, Option<Point>),
}

impl Editor {
    pub(super) fn cancel(&mut self) -> bool {
        let choosing = matches!(self, Self::Choosing(_));
        *self = Self::default();
        choosing
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        remaps: &mut Remaps<'_>,
        pad: Option<&PadEntry>,
        key: &str,
        find: Option<usize>,
    ) -> Option<Response> {
        if let Some(i) = find {
            *self = Self::Show(Point::Button(i), None);
        }
        let layout = StudioLayout::detect(pad, crate::glyphs::Style::Xbox);
        let (source, hint) = match *self {
            Self::Choosing(point) => {
                let words = match point {
                    Point::Button(_) => en("Choose what {} sends."),
                    Point::Trigger(_) => en("Choose the trigger to use for {}."),
                };
                (Some(point), trf(words, &[&point.label(layout)]))
            }
            Self::Show(first, Some(second)) => {
                let (from, to) = match first {
                    Point::Button(_) => (first, second),
                    Point::Trigger(_) => (second, first),
                };
                (
                    None,
                    format!("{} → {}", from.label(layout), to.label(layout)),
                )
            }
            _ => (
                None,
                tr("Press a control on the picture to change it.").to_owned(),
            ),
        };
        flush_group_run(ui.ctx());
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        ui.label(RichText::new(hint).color(*ON_SURFACE));
        if let Some(press) = controller_studio::picture(ui, layout, pad, key, source) {
            *self = match source {
                Some(first) if first == press => Self::Idle,
                Some(first) if remaps.assign(first, press) => Self::Show(first, Some(press)),
                _ => Self::Choosing(press),
            };
            ui.ctx().request_repaint();
        }
        let point = match *self {
            Self::Idle => return None,
            Self::Choosing(point) | Self::Show(point, _) => point,
        };
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        let response = match point {
            Point::Button(i) => {
                let response = button_row(ui, remaps, i, layout);
                if matches!(i, 7 | 8) {
                    let axis = 2 * (i - 7);
                    axis_row(ui, remaps, axis);
                    axis_row(ui, remaps, axis + 1);
                }
                response
            }
            Point::Trigger(i) => axis_row(ui, remaps, 4 + i),
        };
        flush_group_run(ui.ctx());
        if egui::Popup::is_any_open(ui.ctx()) {
            *self = Self::Show(point, None);
        }
        if matches!(self, Self::Choosing(_)) && quiet_button(ui, "Cancel").clicked() {
            self.cancel();
        }
        find.map(|_| response)
    }
}

impl Launcher {
    /// The button of [`FINDS`] that was just pressed on a controller of the chosen model. A press on
    /// another one has the page show that controller first.
    pub(super) fn pressed_to_find(
        &mut self,
        ui: &Ui,
        pads: &PadsView,
        commands: &mut Vec<Command>,
    ) -> Option<usize> {
        let mut pressed = None;
        let mut held = std::collections::BTreeMap::new();
        for pad in &pads.pads {
            let Some(read) = pad.read_raw.as_ref() else {
                continue;
            };
            // As SDL numbers the buttons, not as they are sent.
            let now = read().0;
            // Held since before the page opened, or the controller came, is no press on it.
            let before = self.controller_held.get(&pad.index).copied().unwrap_or(now);
            *held.entry(pad.index).or_default() |= now;
            let button = FINDS.into_iter().find(|i| now & !before & (1 << *i) != 0);
            pressed = pressed.or_else(|| Some((pad, button?)));
        }
        self.controller_held = held;
        let busy = self.controller_test.captures()
            || !matches!(self.dialog, Dialog::None)
            || egui::Popup::is_any_open(ui.ctx());
        if busy {
            self.controller_find = None;
            return None;
        }
        let Some((pad, button)) = pressed else {
            let shown = self
                .controller_find
                .take_if(|(key, _)| *key == self.controller_key);
            return shown.map(|(_, button)| button);
        };
        if pad.key == self.controller_key {
            self.controller_find = None;
            return Some(button);
        }
        commands.push(Command::EditController {
            key: pad.key.clone(),
            name: pad.name.clone(),
        });
        self.controller_find = Some((pad.key.clone(), button));
        ui.ctx().request_repaint();
        None
    }
}
