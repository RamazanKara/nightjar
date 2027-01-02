//! Portable touch shortcuts. A layout and its choice travel with the normal settings layer.
//! The default layer is empty so an unused panel needs no layout, timer or input state.

use crate::shortcuts::{self, Shortcut};
use crate::touch_modes::TouchMode;
use serde::{Deserialize, Serialize};

mod android;
mod controller;
pub use controller::{Contact, Controller, Target};
mod engine;
mod gesture;
mod grid;
pub use engine::{Edge, Engine, Input};
pub use gesture::{Gesture, Tap};
pub use grid::Grid;
pub const MAX_LAYOUTS: usize = 32;
pub const MAX_BUTTONS: usize = 32;
/// How many controls of its own pad Android takes from one layout.
const MAX_PAD_BUTTONS: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    #[default]
    Off,
    Left,
    Right,
    Popup,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pencil {
    #[default]
    RightClick,
    Popup,
    Shortcut(Shortcut),
    PencilOnly,
    Off,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    pub placement: Placement,
    pub last_placement: Placement,
    pub center_popup: bool,
    pub layouts: Vec<Layout>,
    pub selected: usize,
    pub gesture: Gesture,
    pub stay_open: bool,
    pub double_tap: Pencil,
    pub squeeze: Pencil,
}

impl Panel {
    pub fn active(&self) -> Option<&Layout> {
        self.layouts.get(self.selected)
    }

    pub fn enabled(&self) -> bool {
        self.placement != Placement::Off && self.active().is_some()
    }

    pub fn needs_runtime(&self) -> bool {
        self.enabled()
            || self.squeeze != Pencil::RightClick
            || self.double_tap != Pencil::RightClick
    }

    /// Imports and copies never replace a layout solely on a name match.
    pub fn available_name(&self, desired: &str) -> String {
        let desired = desired.trim();
        for n in 1.. {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!(" ({n})")
            };
            let mut used = suffix.len();
            let mut name = desired
                .chars()
                .take_while(|ch| {
                    used += ch.len_utf16();
                    used <= shortcuts::MAX_NAME
                })
                .collect::<String>();
            name.push_str(&suffix);
            if !self.layouts.iter().any(|l| l.name == name) {
                return name;
            }
        }
        unreachable!("layouts are bounded")
    }

    pub fn duplicate(&mut self, index: usize, name: String) -> bool {
        let Some(mut layout) = self.layouts.get(index).cloned() else {
            return false;
        };
        layout.name = name;
        self.add(layout)
    }

    pub fn add(&mut self, layout: Layout) -> bool {
        if self.layouts.len() >= MAX_LAYOUTS
            || !layout.valid()
            || self.layouts.iter().any(|l| l.name == layout.name)
        {
            return false;
        }
        self.selected = self.layouts.len();
        self.layouts.push(layout);
        true
    }
}

/// Unknown, newer-version, and Android-only layout data kept unchanged across import and export.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preserve {
    /// Unknown top-level JSON fields (including non-empty `touch_zones` and newer `touch_mode`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
    /// Android `custom_buttons` entries this device cannot show (gamepad, slider, switch layout).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_buttons: Vec<serde_json::Value>,
    /// Per-button extra fields from the portable `buttons` view, keyed by button ID.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub button_fields:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>,
    /// Per-button extra fields from the Android `custom_buttons` view, keyed by button ID.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub custom_fields:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>,
}

impl Preserve {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
            && self.custom_buttons.is_empty()
            && self.button_fields.is_empty()
            && self.custom_fields.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub name: String,
    pub touch_mode: Option<TouchMode>,
    pub buttons: Vec<Button>,
    /// Android gamepad controls are carried unchanged through a keyboard layout edit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gamepad: Vec<serde_json::Value>,
    /// Unknown, newer-version, and Android-only data kept unchanged across import and export.
    #[serde(default, skip_serializing_if = "Preserve::is_empty")]
    pub preserve: Preserve,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Binding {
    Keys(Vec<String>),
    Mouse(u8),
    Scroll(i8),
    /// A snapshot avoids silently redirecting a binding if a saved ID is later reused.
    Saved(Shortcut),
    Group {
        close_after_press: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    Tap,
    Repeat,
    #[default]
    Hold,
    Toggle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepOpen {
    #[default]
    Panel,
    Close,
    Stay,
}

impl KeepOpen {
    pub fn is_default(&self) -> bool {
        *self == Self::Panel
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Button {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub binding: Binding,
    pub press: Press,
    #[serde(default, skip_serializing_if = "KeepOpen::is_default")]
    pub keep_open: KeepOpen,
    pub group: String,
    pub opacity: u8,
    /// Top left and size, as fractions of the usable Android control surface.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

// Constructors, edits and the portable JSON reader admit only finite coordinates.
impl Eq for Button {}

fn label(s: &str) -> bool {
    !s.trim().is_empty()
        && s.encode_utf16().count() <= shortcuts::MAX_NAME
        && !s.chars().any(char::is_control)
}

fn geometry(x: f32, y: f32, width: f32, height: f32) -> bool {
    x >= 0.
        && y >= 0.
        && (0.04..=0.8).contains(&width)
        && (0.04..=0.8).contains(&height)
        && x + width <= 1.00001
        && y + height <= 1.00001
}

impl Button {
    pub fn new(index: usize, name: impl Into<String>, chord: &str, press: Press) -> Self {
        Self {
            id: format!("key{index}"),
            name: name.into(),
            icon: String::new(),
            binding: Binding::Keys(chord.split('+').map(|s| s.trim().to_owned()).collect()),
            press,
            keep_open: KeepOpen::Panel,
            group: String::new(),
            opacity: 90,
            x: 0.02 + (index % 2) as f32 * 0.105,
            y: 0.02 + (index / 2) as f32 * 0.06,
            width: 0.10,
            height: 0.055,
        }
    }

    fn valid(&self) -> bool {
        shortcuts::valid_id(&self.id)
            && label(&self.name)
            && self.icon.len() <= 32
            && !self.icon.chars().any(char::is_control)
            && self.opacity <= 100
            && geometry(self.x, self.y, self.width, self.height)
            && match &self.binding {
                Binding::Keys(keys) => shortcuts::normalize_keys(keys).is_ok(),
                Binding::Mouse(button) => (1..=5).contains(button),
                Binding::Scroll(n) => matches!(n, -1 | 1),
                Binding::Group { .. } => self.group.is_empty(),
                Binding::Saved(s) => {
                    label(&s.name)
                        && shortcuts::valid_id(&s.id)
                        && if s.steps.is_empty() {
                            shortcuts::normalize_keys(&s.keys).is_ok()
                        } else {
                            shortcuts::timed::validate(&mut s.steps.clone()).is_ok()
                        }
                }
            }
    }
}

impl Layout {
    /// Count of buttons and controls kept in the file that this device does not show.
    pub fn unshown_count(&self) -> usize {
        self.gamepad.len() + self.preserve.custom_buttons.len()
    }

    /// Pick a stable identifier, including when a removed slot is reused after import.
    pub fn new_button(&self, label: &str) -> Option<Button> {
        let count = self.buttons.len() + self.gamepad.len();
        if count >= MAX_BUTTONS {
            return None;
        }
        let mut b = Button::new(count, label, "SPACE", Press::Tap);
        b.id = (0..).map(|id| format!("key{id}")).find(|id| {
            self.buttons.iter().all(|other| other.id != *id)
                && self.gamepad.iter().all(|v| v["id"].as_str() != Some(id))
                && self
                    .preserve
                    .custom_buttons
                    .iter()
                    .all(|v| v["id"].as_str() != Some(id))
        })?;
        Some(b)
    }

    /// The player chose how `id` is pressed: a newer app's way, kept since the import, goes.
    pub fn press_chosen(&mut self, id: &str) {
        self.clear_preserved_button_field(id, "press");
    }

    /// The player chose whether `id` keeps the pop-up open: a newer app's value goes.
    pub fn keep_open_chosen(&mut self, id: &str) {
        self.clear_preserved_button_field(id, "keep_open");
    }

    fn clear_preserved_button_field(&mut self, id: &str, field: &str) {
        for kept in [
            &mut self.preserve.button_fields,
            &mut self.preserve.custom_fields,
        ] {
            if let Some(fields) = kept.get_mut(id) {
                fields.remove(field);
                if fields.is_empty() {
                    kept.remove(id);
                }
            }
        }
    }

    pub fn remove_button(&mut self, index: usize) {
        let removed = self.buttons.remove(index);
        self.preserve.button_fields.remove(&removed.id);
        self.preserve.custom_fields.remove(&removed.id);
        for b in &mut self.buttons {
            if b.group == removed.id {
                b.group.clear();
            }
        }
    }

    pub fn positions(&self, group: &str) -> Vec<usize> {
        let mut indices: Vec<_> = (0..self.buttons.len())
            .filter(|&i| self.buttons[i].group == group)
            .collect();
        indices.sort_by(|&a, &b| {
            let (a, b) = (&self.buttons[a], &self.buttons[b]);
            a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x))
        });
        indices
    }

    /// The grid follows Android reading order. Exchange places within the current
    /// group and keep every resized rectangle on the exported control surface.
    pub fn move_button(&mut self, index: usize, delta: isize) {
        let group = &self.buttons[index].group;
        let order = self.positions(group);
        let Some(other) = order
            .iter()
            .position(|&i| i == index)
            .and_then(|i| i.checked_add_signed(delta))
            .and_then(|i| order.get(i))
            .copied()
        else {
            return;
        };
        let (x, y) = (self.buttons[index].x, self.buttons[index].y);
        let (ox, oy) = (self.buttons[other].x, self.buttons[other].y);
        let a = &mut self.buttons[index];
        a.x = ox.min(1. - a.width);
        a.y = oy.min(1. - a.height);
        let b = &mut self.buttons[other];
        b.x = x.min(1. - b.width);
        b.y = y.min(1. - b.height);
        self.buttons.swap(index, other);
    }

    pub fn valid(&self) -> bool {
        let mut ids = std::collections::HashSet::new();
        label(&self.name)
            && self.buttons.len() + self.gamepad.len() <= MAX_BUTTONS
            && self.buttons.iter().all(|b| {
                b.valid()
                    && ids.insert(b.id.as_str())
                    && (b.group.is_empty()
                        || self.buttons.iter().any(|parent| {
                            parent.id == b.group && matches!(parent.binding, Binding::Group { .. })
                        }))
            })
            && self.buttons.len() + self.preserve.custom_buttons.len() <= MAX_PAD_BUTTONS
            && self
                .gamepad
                .iter()
                .chain(&self.preserve.custom_buttons)
                .all(|v| {
                    v["id"]
                        .as_str()
                        .is_some_and(|id| shortcuts::valid_id(id) && ids.insert(id))
                })
            && self.preserve.fields.keys().all(|key| {
                matches!(key.as_str(), "touch_mode" | "touch_zones")
                    || !android::TOP_KNOWN_KEYS.contains(&key.as_str())
            })
    }

    /// The caller translates the example names and labels when adding them to a profile.
    pub fn examples(t: impl Fn(&'static str) -> &'static str) -> Vec<Self> {
        use Press::{Hold, Repeat, Tap, Toggle};
        let make = |name: &str, touch_mode, entries: &[(&'static str, &str, Press)]| Self {
            name: name.into(),
            touch_mode,
            buttons: entries
                .iter()
                .enumerate()
                .map(|(i, &(label, chord, press))| Button::new(i, t(label), chord, press))
                .collect(),
            gamepad: vec![],
            preserve: Preserve::default(),
        };
        let mut layouts = vec![
            make(
                "Photoshop",
                Some(TouchMode::Off),
                &[
                    (en("Undo"), "CTRL+Z", Tap),
                    (en("Redo"), "CTRL+SHIFT+Z", Tap),
                    (en("Brush −"), "LEFT_BRACKET", Repeat),
                    (en("Brush +"), "RIGHT_BRACKET", Repeat),
                    (en("Brush"), "B", Tap),
                    (en("Eraser"), "E", Tap),
                    (en("Pan"), "SPACE", Hold),
                    (en("Pick color"), "ALT", Hold),
                    (en("Straight line"), "SHIFT", Toggle),
                ],
            ),
            make(
                t(en("General")),
                None,
                &[
                    (en("Copy"), "CTRL+C", Tap),
                    (en("Paste"), "CTRL+V", Tap),
                    (en("Undo"), "CTRL+Z", Tap),
                    (en("Escape"), "ESC", Tap),
                ],
            ),
        ];
        for (button, icon) in layouts[0].buttons.iter_mut().zip([
            "undo", "redo", "minus", "plus", "brush", "eraser", "hand", "dropper", "line",
        ]) {
            button.icon = icon.into();
        }
        layouts
    }
}

/// Marks an example's text for the language tables; the app translates it.
const fn en(text: &'static str) -> &'static str {
    text
}

#[cfg(test)]
mod tests;
