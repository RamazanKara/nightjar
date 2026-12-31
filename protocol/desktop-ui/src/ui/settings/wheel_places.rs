//! The wheel's eight places right on the Controller section: press one, then choose what it runs from
//! the list beside it. "Places on the wheel" leads to the same choices on a page of their own
//! (`wheel_page`), which a PC's shortcuts and the search open too.

use super::*;
use crate::ui::controller_studio::Chosen;
use crate::ui::radial_wheel::{self, Shown, WheelToggles};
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

/// The names the places keep the focus under.
const KEYS: [&str; SECTOR_COUNT] = [
    "wheel-place:0",
    "wheel-place:1",
    "wheel-place:2",
    "wheel-place:3",
    "wheel-place:4",
    "wheel-place:5",
    "wheel-place:6",
    "wheel-place:7",
];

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

/// Everything a place can hold here, by group, each with its name.
fn choices(saved: &[Shortcut]) -> [(&'static str, Vec<(Slot, String)>); 4] {
    let actions = Sector::ALL.map(|sector| {
        let name = radial_wheel::sector_label(sector, EVERYTHING);
        (Slot::Action(sector), name.to_owned())
    });
    let keys = BUILT_INS.iter().map(|chord| {
        let name = crate::stream_menu::built_in_label(chord.id);
        (Slot::BuiltIn(chord.id), name.to_owned())
    });
    let offered = |id: &str| {
        crate::stream_menu::ASSIGNABLE
            .iter()
            .any(|(each, _)| *each == id)
    };
    let tiles = wheel_slots::tiles()
        .filter(|tile| offered(tile.id))
        .map(|tile| {
            let name = radial_wheel::tile_label(tile.id);
            (Slot::Tile(tile.id), name.to_owned())
        });
    let shortcuts = saved
        .iter()
        .filter_map(|s| Some((Slot::shortcut(&s.id, &s.keys)?, s.name.clone())));
    [
        (en("Wheel actions"), actions.to_vec()),
        (en("Built-in shortcuts"), keys.collect()),
        (en("Control Center"), tiles.collect()),
        (en("Keyboard shortcuts"), shortcuts.collect()),
    ]
}

/// The list of what `place` can run; the one picked.
fn picker(
    ui: &mut Ui,
    wheel: &Wheel,
    place: Place,
    shown: &str,
    saved: &[Shortcut],
    tall: f32,
) -> (Response, Option<Slot>) {
    let mut picked = None;
    let last_way_out = wheel.is_last_way_out(place);
    let width = ui.available_width().min(240.0);
    let across = Layout::left_to_right(Align::Center).with_cross_justify(true);
    let combo = Combo::from_id_salt("controller-wheel-runs")
        .width(width)
        .selected_text(shown);
    let shown = ui.allocate_ui_with_layout(vec2(width, tall), across, |ui| {
        combo.show_ui(ui, |ui| {
            let mut choice = |ui: &mut Ui, slot: Slot, name: &str| {
                let allowed = !last_way_out || slot.is_way_out();
                let selected = *wheel.slot(place) == slot;
                ui.add_enabled_ui(allowed, |ui| {
                    if ui.selectable_label(selected, name).clicked() {
                        picked = Some(slot);
                    }
                });
            };
            choice(ui, Slot::Empty, tr("Nothing"));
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
    });
    (shown.inner.response, picked)
}

pub(super) fn draw(
    ui: &mut Ui,
    s: &mut Settings,
    saved: &[Shortcut],
    chosen: &mut Chosen,
    tv: bool,
    links: &mut Vec<(&'static str, Response)>,
) {
    /// From here the list stands beside the wheel, with this much for it.
    const WIDE_FROM: f32 = 600.0;
    const BESIDE: f32 = 260.0;
    let before = Wheel::parse(&s.radial_wheel_slots);
    let mut wheel = before.clone();
    let mut place = Place::from_index(chosen.place).unwrap_or(Place::ALL[0]);
    let shown: [Shown<'_>; SECTOR_COUNT] = Place::ALL.map(|place| {
        let seat = before.seat(place, saved, HostPlatform::Windows);
        radial_wheel::shown(seat, EVERYTHING, |_| true)
    });
    let width = ui.available_width();
    let wide = width >= WIDE_FROM;
    let size = Size {
        height: if tv { 72.0 } else { Size::CONTROL.height },
        ..Size::CONTROL
    };
    let mut open_list = false;
    ui.add_space(crate::theme::plugin_metrics::gap(space::M));
    if wide {
        ui.horizontal(|ui| {
            let side = (width - BESIDE - crate::theme::plugin_metrics::gap(space::XL)).min(380.0);
            ui.vertical(|ui| {
                ui.set_width(side);
                open_list = places(ui, &shown, &mut place, links);
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
            ui.vertical(|ui| {
                ui.add_space((side - 230.0).max(0.0) / 2.0);
                beside(
                    ui, &before, &mut wheel, place, &shown, saved, size, links, open_list,
                );
            });
        });
    } else {
        ui.vertical_centered(|ui| open_list = places(ui, &shown, &mut place, links));
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        beside(
            ui, &before, &mut wheel, place, &shown, saved, size, links, open_list,
        );
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    chosen.place = place.index();
    if wheel != before {
        s.radial_wheel_slots = wheel.encode();
    }
}

/// The wheel, with the place pressed or reached last as the chosen one; whether one was pressed.
fn places(
    ui: &mut Ui,
    shown: &[Shown<'_>; SECTOR_COUNT],
    place: &mut Place,
    links: &mut Vec<(&'static str, Response)>,
) -> bool {
    let mut pressed = false;
    let responses = radial_wheel::editor(ui, shown, &NAMES.map(tr), *place);
    for ((response, key), at) in responses.into_iter().zip(KEYS).zip(Place::ALL) {
        if response.clicked() {
            (*place, pressed) = (at, true);
        } else if !pressed && response.has_focus() {
            // The wheel marks the place with the focus, and the list beside it is that one's.
            *place = at;
        }
        links.push((key, response));
    }
    pressed
}

/// What the chosen place runs, and the two ways to fill the whole wheel.
#[allow(clippy::too_many_arguments)]
fn beside(
    ui: &mut Ui,
    before: &Wheel,
    wheel: &mut Wheel,
    place: Place,
    shown: &[Shown<'_>; SECTOR_COUNT],
    saved: &[Shortcut],
    size: Size,
    links: &mut Vec<(&'static str, Response)>,
    open_list: bool,
) {
    ui.label(
        RichText::new(tr(NAMES[place.index()]))
            .font(semibold(text::BODY))
            .color(ON_SURFACE),
    );
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    let label = shown[place.index()].label;
    let (list, picked) = picker(ui, before, place, label, saved, size.height);
    name_for_readers(
        ui,
        &list,
        NAMES[place.index()],
        en(
            "Select a place, then choose what it runs. Leave and Quit game always count down for two seconds first, so you can still cancel.",
        ),
    );
    if open_list {
        // The place is chosen: the next press is on what it runs.
        list.request_focus();
    }
    links.push(("wheel-place-runs", list));
    if before.is_last_way_out(place) {
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        ui.label(
            RichText::new(tr(
                "The wheel always keeps one place for Control Center or Leave.",
            ))
            .font(regular(text::CAPTION))
            .color(ON_SURFACE_VARIANT),
        );
    }
    if let Some(slot) = picked {
        // The list offers nothing the wheel refuses.
        let _ = wheel.set(place, slot);
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::M));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(
            crate::theme::plugin_metrics::gap(space::S),
            crate::theme::plugin_metrics::gap(space::S),
        );
        let words = tr("Suggested for Windows");
        let windows = button_with(ui, None, None, words, None, Tone::Quiet, size);
        if windows.clicked() {
            *wheel = Wheel::windows();
        }
        links.push(("wheel-suggested", windows));
        if *before != Wheel::default() {
            let reset = button_with(ui, None, None, tr("Reset"), None, Tone::Plain, size);
            if reset.clicked() {
                *wheel = Wheel::default();
                // This button goes: the focus goes on from the list over it.
                ui.memory_mut(|m| m.request_focus(links[links.len() - 2].1.id));
            }
            links.push(("wheel-reset", reset));
        }
    });
}
