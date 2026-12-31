//! Settings → Controller → Places on the wheel: what sits in each of the 8 places of the Hold Start
//! wheel (`nightjar_policy::wheel_slots`). The page is the wheel itself: choose a place on it, then
//! what the place runs from the list under it.

use super::radial_wheel::{self, Shown, WheelToggles};
use super::*;
use nightjar_policy::http::HostPlatform;
use nightjar_policy::radial_wheel::{Place, SECTOR_COUNT, Sector};
use nightjar_policy::shortcuts::{BUILT_INS, Shortcut};
use nightjar_policy::wheel_slots::{self, Slot, Wheel};

/// Where each place is, clockwise from the top.
const NAMES: [&str; SECTOR_COUNT] = [
    en("Top"),
    en("Top right"),
    en("Right"),
    en("Bottom right"),
    en("Bottom"),
    en("Bottom left"),
    en("Left"),
    en("Top left"),
];

const HELP: &str = en(
    "Select a place, then choose what it runs. Leave and Quit game always count down for two seconds first, so you can still cancel.",
);
const LAST_WAY_OUT: &str = en("The wheel always keeps one place for Control Center or Leave.");

/// In the settings nothing streams: every place shows as it does on a stream that has it all.
const EVERYTHING: WheelToggles = WheelToggles {
    controller_mouse_active: false,
    controller_mouse_available: true,
    screenshot_available: true,
    leaving: nightjar_policy::launch::Leaving::Game,
    virtual_keyboard_visible: false,
    stats_overlay_visible: false,
    dvr_available: true,
    mic_available: true,
    mic_muted: false,
};

fn chosen_id() -> Id {
    Id::unique("wheel-page-place")
}

fn seat_shown<'a>(wheel: &Wheel, place: Place, saved: &'a [Shortcut]) -> Shown<'a> {
    let seat = wheel.seat(place, saved, HostPlatform::Windows);
    radial_wheel::shown(seat, EVERYTHING, |_| true)
}

/// Everything a place can hold on this device, by group, each with the words the list shows.
fn choices(saved: &[Shortcut]) -> Vec<(&'static str, Vec<(Slot, String)>)> {
    let named = |slot: Slot, name: &str| (slot, name.to_owned());
    let actions = Sector::ALL
        .map(|sector| {
            named(
                Slot::Action(sector),
                radial_wheel::sector_label(sector, EVERYTHING),
            )
        })
        .to_vec();
    let keys = BUILT_INS
        .iter()
        .map(|chord| {
            named(
                Slot::BuiltIn(chord.id),
                crate::stream_menu::built_in_label(chord.id),
            )
        })
        .collect();
    let tiles = wheel_slots::tiles()
        .filter(|tile| {
            crate::stream_menu::ASSIGNABLE
                .iter()
                .any(|(id, _)| *id == tile.id)
        })
        .map(|tile| named(Slot::Tile(tile.id), radial_wheel::tile_label(tile.id)))
        .collect();
    let shortcuts = saved
        .iter()
        .filter_map(|s| Some(named(Slot::shortcut(&s.id, &s.keys)?, &s.name)))
        .collect();
    vec![
        (en("Wheel actions"), actions),
        (en("Built-in shortcuts"), keys),
        (en("Control Center"), tiles),
        (en("Keyboard shortcuts"), shortcuts),
    ]
}

/// The list for `place`; the slot picked in it.
fn picker(
    ui: &mut Ui,
    wheel: &Wheel,
    place: Place,
    shown: &str,
    saved: &[Shortcut],
) -> (Response, Option<Slot>) {
    let mut picked = None;
    let last_way_out = wheel.is_last_way_out(place);
    let response = Combo::from_id_salt("wheel-place-runs")
        .width(220.0)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            let mut choice = |ui: &mut Ui, slot: Slot, name: &str| {
                let allowed = !last_way_out || slot.is_way_out();
                let selected = *wheel.slot(place) == slot;
                ui.add_enabled_ui(allowed, |ui| {
                    if ui.selectable_label(selected, name).clicked() {
                        picked = Some(slot);
                    }
                });
            };
            choice(ui, Slot::Empty, tr(en("Nothing")));
            for (group, slots) in choices(saved) {
                if slots.is_empty() {
                    continue;
                }
                ui.label(
                    RichText::new(tr(group))
                        .font(semibold(text::CAPTION))
                        .color(ON_SURFACE_VARIANT),
                );
                for (slot, name) in slots {
                    choice(ui, slot, &name);
                }
            }
        })
        .response;
    (response, picked)
}

impl Launcher {
    pub(super) fn wheel_page(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let saved = self.shortcuts.data.clone();
        let before = Wheel::parse(&self.settings.radial_wheel_slots);
        let mut wheel = before.clone();
        let mut chosen = ui
            .data(|d| d.get_temp::<usize>(chosen_id()))
            .and_then(Place::from_index)
            .unwrap_or(Place::ALL[0]);
        column(ui, SETTINGS_W, |ui| {
            ui.label(
                RichText::new(tr(HELP))
                    .font(regular(text::BODY))
                    .color(ON_SURFACE_VARIANT),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            let shown = Place::ALL.map(|place| seat_shown(&before, place, &saved));
            let places = ui
                .vertical_centered(|ui| radial_wheel::editor(ui, &shown, &NAMES.map(tr), chosen))
                .inner;
            let mut open_list = false;
            for (index, response) in places.iter().enumerate() {
                self.focus_item(response, &format!("wheel-place:{index}"), index == 0);
                if response.clicked()
                    && let Some(place) = Place::from_index(index)
                {
                    chosen = place;
                    open_list = true;
                }
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            let mut picked = None;
            let list = row(ui, NAMES[chosen.index()], "", |ui| {
                let label = shown[chosen.index()].label;
                let (response, slot) = picker(ui, &before, chosen, label, &saved);
                picked = slot;
                response
            });
            self.focus_item(&list, "wheel-place-runs", false);
            if open_list {
                // The place is chosen: the next press is on what it runs.
                list.request_focus();
            }
            if before.is_last_way_out(chosen) {
                ui.label(
                    RichText::new(tr(LAST_WAY_OUT))
                        .font(regular(text::CAPTION))
                        .color(ON_SURFACE_VARIANT),
                );
            }
            if let Some(slot) = picked {
                // The list offers nothing the wheel refuses.
                let _ = wheel.set(chosen, slot);
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            button_line(ui, |ui| {
                if quiet_button(ui, "Suggested for Windows").clicked() {
                    wheel = Wheel::windows();
                }
                let reset = ui
                    .add_enabled_ui(before != Wheel::default(), |ui| quiet_button(ui, "Reset"))
                    .inner;
                if reset.clicked() {
                    wheel = Wheel::default();
                    // This button is off now: the focus goes on from the wheel.
                    places[chosen.index()].request_focus();
                }
            });
        });
        ui.data_mut(|d| d.insert_temp(chosen_id(), chosen.index()));
        if wheel != before {
            self.settings.radial_wheel_slots = wheel.encode();
            commands.push(Command::SaveSettings);
        }
    }

    /// An import replaced the saved shortcuts: the wheel keeps only those that are in the new list.
    pub(super) fn keep_wheel_shortcuts(&mut self, commands: &mut Vec<Command>) {
        let mut wheel = Wheel::parse(&self.settings.radial_wheel_slots);
        if wheel.retain(&self.shortcuts.data) {
            self.settings.radial_wheel_slots = wheel.encode();
            commands.push(Command::SaveSettings);
        }
    }

    /// The saved shortcuts changed from `before` in Nightjar's own editor: the wheel's places
    /// follow. True when the settings changed and need saving.
    pub fn follow_wheel_shortcuts(&mut self, before: &[Shortcut]) -> bool {
        let mut wheel = Wheel::parse(&self.settings.radial_wheel_slots);
        let changed = wheel.follow(before, &self.shortcuts.data);
        if changed {
            self.settings.radial_wheel_slots = wheel.encode();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(saved: &[Shortcut]) -> Vec<String> {
        choices(saved)
            .into_iter()
            .flat_map(|(_, slots)| slots)
            .map(|(_, name)| name)
            .collect()
    }

    /// The list has everything the desktop can run, each once, and no PC commands.
    #[test]
    fn the_list_offers_each_choice_once() {
        let mut shortcuts = crate::shortcuts::Shortcuts::default();
        shortcuts
            .save_chord(None, "Push to talk", "CTRL+F9", "desktop")
            .unwrap();
        let words = words(&shortcuts.data);
        for there in ["Control Center", "Switch window", "Quality", "Push to talk"] {
            assert_eq!(words.iter().filter(|w| *w == there).count(), 1, "{there}");
        }
        assert!(!words.iter().any(|w| w == "PC commands" || w == "Zoom"));
        let slots: Vec<String> = choices(&shortcuts.data)
            .into_iter()
            .flat_map(|(_, slots)| slots)
            .map(|(slot, _)| slot.text())
            .collect();
        let once: std::collections::HashSet<&String> = slots.iter().collect();
        assert_eq!(once.len(), slots.len());
    }
}
