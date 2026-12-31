//! What is under More: the modules `nightjar_policy::control_center` sorts everything else into, as a grid of
//! three to a row. Each opens its page in the same panel.

use std::borrow::Cow;

use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use nightjar_policy::control_center::{Dock, Module};

use super::super::{design_tokens as tokens, space};
use super::geometry;
use super::tile::{self, Item, Look, item_id};
use crate::glyphs::Icon;
use crate::strings::{en, tr};

const COLUMNS: usize = 3;
const TILE_H: f32 = tokens::SIZE_CONTROL_CENTER_CARD;
const GAP: f32 = space::S;

/// The module's name in the chosen language.
pub fn tab_label(tab: Module) -> &'static str {
    let key = match tab {
        Module::Quick => en("Quick"),
        Module::Picture => en("Picture"),
        Module::Audio => en("Audio"),
        Module::Clips => en("Clips"),
        Module::Pc => en("PC"),
        Module::Controller => en("Controller"),
        Module::Guests => en("Guests"),
        Module::Power => en("Power"),
        Module::Split => en("Split screen"),
    };
    debug_assert_eq!(key, tab.label().en);
    tr(key)
}

fn icon(tab: Module) -> Icon {
    match tab {
        Module::Quick => Icon::Quick,
        Module::Picture => Icon::Picture,
        Module::Audio => Icon::Speaker,
        Module::Clips => Icon::Clips,
        Module::Pc => Icon::Screen,
        Module::Controller => Icon::Controller,
        Module::Guests => Icon::Guests,
        Module::Power => Icon::Power,
        Module::Split => Icon::Split,
    }
}

/// A module's own focus and interaction id in the grid.
pub fn tab_id(tab: Module) -> Id {
    Id::unique(("control-center-tab", tab.key()))
}

/// The grid's tile that leaves the stream for Nightjar's settings.
pub const SETTINGS: &str = "app_settings";

/// What a tile of the grid opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    Module(Module),
    Settings,
}

/// The modules `dock` holds, as tiles that open them, and Settings last where the stream can be left for
/// them. `state` is what stands under a module's name.
pub fn grid<'a>(
    ui: &mut Ui,
    dock: &Dock,
    settings: bool,
    state: impl Fn(Module) -> Option<Cow<'a, str>>,
) -> Option<Opened> {
    let least = geometry::room(ui.ctx()).target();
    let width = ui.available_width();
    let cell = ((width - GAP * (COLUMNS as f32 - 1.0)) / COLUMNS as f32).floor();
    let settings = settings.then(|| {
        let item = Item::new(SETTINGS, Icon::Sliders, tr("Settings"));
        (Opened::Settings, item_id(SETTINGS), item)
    });
    let items: Vec<(Opened, Id, Item<'_>)> = dock
        .pages
        .iter()
        .map(|page| {
            let module = page.module;
            let item = Item {
                state: state(module),
                ..Item::new(module.key(), icon(module), tab_label(module))
            };
            (Opened::Module(module), tab_id(module), item)
        })
        .chain(settings)
        .collect();
    let font = [14.0, 13.0, 12.0]
        .into_iter()
        .find(|font| {
            items
                .iter()
                .all(|(_, _, item)| tile::need(ui, item, *font) <= cell)
        })
        .unwrap_or(12.0);
    let look = Look { font, filled: true };
    let rows = items.len().div_ceil(COLUMNS) as f32;
    let height = TILE_H.max(least);
    let size = vec2(width, rows * (height + GAP) - GAP);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut opened = None;
    for (place, (opens, id, item)) in items.iter().enumerate() {
        let (column, row) = ((place % COLUMNS) as f32, (place / COLUMNS) as f32);
        let min = pos2(
            area.left() + column * (cell + GAP),
            area.top() + row * (height + GAP),
        );
        let rect = Rect::from_min_size(min, vec2(cell, height));
        let response = tile::tile(ui, rect, *id, item, look);
        if place == 0 && ui.ctx().memory(|m| m.focused().is_none()) {
            response.request_focus();
        }
        if response.clicked() {
            response.request_focus();
            opened = Some(*opens);
        }
    }
    opened
}
