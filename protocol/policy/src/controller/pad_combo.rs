//! User-defined controller button combinations that press and hold a chosen PC controller button
//! (Guide, Quick Access, or any remappable button) during a stream (`nightjar#471`).
//!
//! One [`Gate`] follows one physical controller in canonical Moonlight button flags
//! ([`crate::gamepad_constants::button`]). Physical buttons go in before single-button remapping;
//! [`Output::physical`] continues through remapping, and [`Output::injected`] is ORed into the
//! controller's final wire flags after remapping and face-button swap so Guide and Quick Access
//! still reach the PC even with "Keep Steam buttons on this device" enabled.
//!
//! With no combinations saved, callers never construct or consult a [`Gate`].

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::controller::pad_shortcut;
use crate::gamepad_constants::button;
use crate::input_glyphs::{Face, Style};

/// How long a combo-member button waits alone (or after a shorter combo that has a strict superset)
/// before passing through to the PC or activating the shorter combo.
pub const CHORD_WINDOW_MS: u64 = 80;
/// Minimum duration the PC sees a withheld button or superset-tapped target when released early,
/// matching [`pad_shortcut::TAP_MS`] so 30–60 Hz games do not miss it.
pub const TAP_MS: u64 = pad_shortcut::TAP_MS;
/// Minimum number of physical buttons in one combination.
pub const MIN_BUTTONS: usize = 2;
/// Maximum number of physical buttons in one combination.
pub const MAX_BUTTONS: usize = 4;
/// Maximum number of saved combinations.
pub const MAX_COMBOS: usize = 16;
/// Maximum JSON size accepted when loading saved combinations.
pub const MAX_BYTES: usize = 16 * 1024;

/// A physical controller button that can participate in a combination, ordered by SDL3
/// `SDL_GamepadButton` index (`0..21`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ComboButton {
    A = 0,
    B = 1,
    X = 2,
    Y = 3,
    Back = 4,
    Guide = 5,
    Start = 6,
    Ls = 7,
    Rs = 8,
    Lb = 9,
    Rb = 10,
    Up = 11,
    Down = 12,
    Left = 13,
    Right = 14,
    Misc = 15,
    Paddle1 = 16,
    Paddle2 = 17,
    Paddle3 = 18,
    Paddle4 = 19,
    Touchpad = 20,
}

/// Controller-specific back-paddle naming when the connected controller is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PaddleNames {
    /// Neutral names when no specific back-paddle controller is detected: Paddle 1–4.
    #[default]
    Neutral,
    /// Valve Steam Controller / Steam Deck: L4, R4, L5, R5 (`PADDLE2`, `PADDLE1`, `PADDLE4`, `PADDLE3`).
    Steam,
    /// Xbox Elite (Series 1 & 2): P1–P4.
    XboxElite,
}

impl PaddleNames {
    /// Stable wire/JNI integer encoding (`0 = Neutral`, `1 = Steam`, `2 = XboxElite`).
    pub const fn code(self) -> i32 {
        match self {
            Self::Neutral => 0,
            Self::Steam => 1,
            Self::XboxElite => 2,
        }
    }

    pub const fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Steam,
            2 => Self::XboxElite,
            _ => Self::Neutral,
        }
    }

    /// Detects controller-specific back-paddle names from USB/Bluetooth VID/PID and device name.
    pub fn detect(vendor_id: u16, product_id: u16, name: &str) -> Self {
        const VALVE_VID: u16 = 0x28DE;
        const MICROSOFT_VID: u16 = 0x045E;
        let lower = name.to_ascii_lowercase();
        if vendor_id == VALVE_VID || lower.contains("steam") || lower.contains("deck") {
            return Self::Steam;
        }
        if (vendor_id == MICROSOFT_VID && matches!(product_id, 0x02E3 | 0x0B00 | 0x0B05 | 0x0B22))
            || (lower.contains("elite") && (vendor_id == MICROSOFT_VID || lower.contains("xbox")))
        {
            return Self::XboxElite;
        }
        Self::Neutral
    }

    /// Detects controller-specific back-paddle names from a desktop pad key (e.g. `"usb:28de:1302"`)
    /// and its display name.
    pub fn of_key_and_name(key: &str, name: &str) -> Self {
        let mut parts = key.split(':');
        let (vid, pid) = match (parts.next(), parts.next(), parts.next()) {
            (Some(_), Some(v), Some(p)) => (
                u16::from_str_radix(v, 16).unwrap_or(0),
                u16::from_str_radix(p, 16).unwrap_or(0),
            ),
            _ => (0, 0),
        };
        Self::detect(vid, pid, name)
    }
}

impl ComboButton {
    /// `(button, moonlight_flag, json_key)` in SDL3 `SDL_GamepadButton` index order (`0..21`).
    const SPECS: [(Self, u32, &'static str); 21] = [
        (Self::A, button::A, "a"),
        (Self::B, button::B, "b"),
        (Self::X, button::X, "x"),
        (Self::Y, button::Y, "y"),
        (Self::Back, button::BACK, "back"),
        (Self::Guide, button::SPECIAL, "guide"),
        (Self::Start, button::PLAY, "start"),
        (Self::Ls, button::LS_CLK, "ls"),
        (Self::Rs, button::RS_CLK, "rs"),
        (Self::Lb, button::LB, "lb"),
        (Self::Rb, button::RB, "rb"),
        (Self::Up, button::UP, "up"),
        (Self::Down, button::DOWN, "down"),
        (Self::Left, button::LEFT, "left"),
        (Self::Right, button::RIGHT, "right"),
        (Self::Misc, button::MISC, "misc"),
        (Self::Paddle1, button::PADDLE1, "paddle1"),
        (Self::Paddle2, button::PADDLE2, "paddle2"),
        (Self::Paddle3, button::PADDLE3, "paddle3"),
        (Self::Paddle4, button::PADDLE4, "paddle4"),
        (Self::Touchpad, button::TOUCHPAD, "touchpad"),
    ];

    /// All 21 physical buttons in SDL3 `SDL_GamepadButton` index order.
    pub const ALL: [Self; 21] = [
        Self::A,
        Self::B,
        Self::X,
        Self::Y,
        Self::Back,
        Self::Guide,
        Self::Start,
        Self::Ls,
        Self::Rs,
        Self::Lb,
        Self::Rb,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Misc,
        Self::Paddle1,
        Self::Paddle2,
        Self::Paddle3,
        Self::Paddle4,
        Self::Touchpad,
    ];

    /// Display order when formatting a chord (`Paddle 1 + Paddle 2`, `LB + RB`, ...).
    pub const DISPLAY_ORDER: [Self; 21] = [
        Self::Paddle1,
        Self::Paddle2,
        Self::Paddle3,
        Self::Paddle4,
        Self::Lb,
        Self::Rb,
        Self::Ls,
        Self::Rs,
        Self::Back,
        Self::Start,
        Self::Guide,
        Self::A,
        Self::B,
        Self::X,
        Self::Y,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Misc,
        Self::Touchpad,
    ];

    /// Canonical Moonlight wire flag for this button.
    pub const fn flag(self) -> u32 {
        Self::SPECS[self as usize].1
    }

    /// Bit in desktop/webOS `1 << SDL_GamepadButton` bitmasks.
    pub const fn sdl_bit(self) -> u32 {
        1u32 << (self as u8)
    }

    /// Stable JSON key for this button.
    pub const fn key(self) -> &'static str {
        Self::SPECS[self as usize].2
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.key() == key)
    }

    pub fn from_flag(flag: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.flag() == flag)
    }

    /// Display order in formatted combinations and button pickers for `paddles`.
    pub const fn display_order(paddles: PaddleNames) -> [Self; 21] {
        match paddles {
            PaddleNames::Steam => [
                Self::Paddle2, // L4
                Self::Paddle1, // R4
                Self::Paddle4, // L5
                Self::Paddle3, // R5
                Self::Lb,
                Self::Rb,
                Self::Ls,
                Self::Rs,
                Self::Back,
                Self::Start,
                Self::Guide,
                Self::A,
                Self::B,
                Self::X,
                Self::Y,
                Self::Up,
                Self::Down,
                Self::Left,
                Self::Right,
                Self::Misc,
                Self::Touchpad,
            ],
            PaddleNames::Neutral | PaddleNames::XboxElite => Self::DISPLAY_ORDER,
        }
    }

    /// Controller-aware button name using neutral paddle names.
    pub fn label(self, style: Style) -> &'static str {
        self.label_for(style, PaddleNames::Neutral)
    }

    /// Controller-aware button name using `paddles` for back-paddle labels.
    pub fn label_for(self, style: Style, paddles: PaddleNames) -> &'static str {
        match self {
            Self::A => style.face(Face::South),
            Self::B => style.face(Face::East),
            Self::X => style.face(Face::West),
            Self::Y => style.face(Face::North),
            Self::Back => style.select(),
            Self::Guide => style.guide(),
            Self::Start => style.start(),
            Self::Ls => "L3",
            Self::Rs => "R3",
            Self::Lb => style.left_shoulder(),
            Self::Rb => style.right_shoulder(),
            Self::Up => "D-pad up",
            Self::Down => "D-pad down",
            Self::Left => "D-pad left",
            Self::Right => "D-pad right",
            Self::Misc => "Share / Misc",
            Self::Paddle1 => match paddles {
                PaddleNames::Steam => "R4",
                PaddleNames::XboxElite => "P1",
                PaddleNames::Neutral => "Paddle 1",
            },
            Self::Paddle2 => match paddles {
                PaddleNames::Steam => "L4",
                PaddleNames::XboxElite => "P2",
                PaddleNames::Neutral => "Paddle 2",
            },
            Self::Paddle3 => match paddles {
                PaddleNames::Steam => "R5",
                PaddleNames::XboxElite => "P3",
                PaddleNames::Neutral => "Paddle 3",
            },
            Self::Paddle4 => match paddles {
                PaddleNames::Steam => "L5",
                PaddleNames::XboxElite => "P4",
                PaddleNames::Neutral => "Paddle 4",
            },
            Self::Touchpad => "Touchpad click",
        }
    }
}

/// Union of all 21 valid Moonlight button flags supported in combinations.
pub const ALL_BUTTONS: u32 = button::A
    | button::B
    | button::X
    | button::Y
    | button::BACK
    | button::SPECIAL
    | button::PLAY
    | button::LS_CLK
    | button::RS_CLK
    | button::LB
    | button::RB
    | button::UP
    | button::DOWN
    | button::LEFT
    | button::RIGHT
    | button::MISC
    | button::PADDLE1
    | button::PADDLE2
    | button::PADDLE3
    | button::PADDLE4
    | button::TOUCHPAD;

/// Converts a desktop/webOS `1 << SDL_GamepadButton` bitmask to Moonlight button flags.
pub fn sdl_mask_to_moonlight(sdl: u32) -> u32 {
    if sdl == 0 {
        return 0;
    }
    let mut out = 0u32;
    for btn in ComboButton::ALL {
        if sdl & btn.sdl_bit() != 0 {
            out |= btn.flag();
        }
    }
    out
}

/// Converts Moonlight button flags to a desktop/webOS `1 << SDL_GamepadButton` bitmask.
pub fn moonlight_mask_to_sdl(moonlight: u32) -> u32 {
    if moonlight == 0 {
        return 0;
    }
    let mut out = 0u32;
    for btn in ComboButton::ALL {
        if moonlight & btn.flag() != 0 {
            out |= btn.sdl_bit();
        }
    }
    out
}

/// Formats a Moonlight button mask as a human-readable chord using neutral paddle names.
pub fn format_buttons(mask: u32, style: Style) -> String {
    format_buttons_for(mask, style, PaddleNames::Neutral)
}

/// Formats a Moonlight button mask as a human-readable chord (`"Paddle 1 + Paddle 2"`, `"L4 + R4"`,
/// `"P1 + P2"`) using the connected controller's style and back-paddle names.
pub fn format_buttons_for(mask: u32, style: Style, paddles: PaddleNames) -> String {
    let parts: Vec<&str> = ComboButton::display_order(paddles)
        .into_iter()
        .filter(|b| mask & b.flag() != 0)
        .map(|b| b.label_for(style, paddles))
        .collect();
    parts.join(" + ")
}

/// What the PC receives when a combination is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Guide,
    QuickAccess,
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Ls,
    Rs,
    Start,
    Back,
    Up,
    Down,
    Left,
    Right,
    Touchpad,
    Misc,
    Paddle1,
    Paddle2,
    Paddle3,
    Paddle4,
}

impl Target {
    /// Display order in the target picker: Guide and Quick Access first, then today's remap list.
    pub const ALL: [Self; 22] = [
        Self::Guide,
        Self::QuickAccess,
        Self::A,
        Self::B,
        Self::X,
        Self::Y,
        Self::Lb,
        Self::Rb,
        Self::Ls,
        Self::Rs,
        Self::Start,
        Self::Back,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Touchpad,
        Self::Misc,
        Self::Paddle1,
        Self::Paddle2,
        Self::Paddle3,
        Self::Paddle4,
    ];

    /// The corresponding physical button, or `None` for Quick Access (which maps to `button::MISC`
    /// with its own name and Steam Controller hint).
    pub const fn button(self) -> Option<ComboButton> {
        match self {
            Self::Guide => Some(ComboButton::Guide),
            Self::QuickAccess => None,
            Self::A => Some(ComboButton::A),
            Self::B => Some(ComboButton::B),
            Self::X => Some(ComboButton::X),
            Self::Y => Some(ComboButton::Y),
            Self::Lb => Some(ComboButton::Lb),
            Self::Rb => Some(ComboButton::Rb),
            Self::Ls => Some(ComboButton::Ls),
            Self::Rs => Some(ComboButton::Rs),
            Self::Start => Some(ComboButton::Start),
            Self::Back => Some(ComboButton::Back),
            Self::Up => Some(ComboButton::Up),
            Self::Down => Some(ComboButton::Down),
            Self::Left => Some(ComboButton::Left),
            Self::Right => Some(ComboButton::Right),
            Self::Touchpad => Some(ComboButton::Touchpad),
            Self::Misc => Some(ComboButton::Misc),
            Self::Paddle1 => Some(ComboButton::Paddle1),
            Self::Paddle2 => Some(ComboButton::Paddle2),
            Self::Paddle3 => Some(ComboButton::Paddle3),
            Self::Paddle4 => Some(ComboButton::Paddle4),
        }
    }

    /// Canonical Moonlight wire flag sent to the PC for this target.
    pub const fn wire_flag(self) -> u32 {
        match self.button() {
            Some(b) => b.flag(),
            None => button::MISC,
        }
    }

    /// Stable JSON key for this target.
    pub const fn key(self) -> &'static str {
        match self.button() {
            Some(b) => b.key(),
            None => "quick_access",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// True when this target requires a virtual Steam Controller on the PC to open Quick Access.
    pub const fn needs_steam_controller(self) -> bool {
        matches!(self, Self::QuickAccess)
    }

    /// Human-readable target label in the controller's style using neutral paddle names.
    pub fn label(self, style: Style) -> &'static str {
        self.label_for(style, PaddleNames::Neutral)
    }

    /// Human-readable target label using `paddles` for back-paddle names.
    pub fn label_for(self, style: Style, paddles: PaddleNames) -> &'static str {
        match self {
            Self::Guide => "Guide",
            Self::QuickAccess => "Quick Access",
            other => other
                .button()
                .expect("non-QuickAccess target has button")
                .label_for(style, paddles),
        }
    }
}

/// One saved button combination: physical buttons mask (Moonlight flags) -> target PC button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComboEntry {
    pub buttons: u32,
    pub target: Target,
}

impl ComboEntry {
    pub const fn rule(self) -> Rule {
        Rule {
            buttons: self.buttons,
            target: self.target.wire_flag(),
        }
    }
}

/// Compact runtime rule for [`Gate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Physical buttons mask (Moonlight flags), 2..=4 bits set.
    pub buttons: u32,
    /// Target wire flag (`button::*`) held while active.
    pub target: u32,
}

/// Combinations already claimed by Nightjar's own shortcuts (all masks in Moonlight button flags).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reserved {
    /// Active Control Center combo mask (0 if unset).
    pub menu: u32,
    /// Secondary Control Center combo mask (e.g. Start+Back+LB+RB on desktop with Start+Back), else 0.
    pub menu_also: u32,
    /// Active Stream exit shortcut combo mask (0 if off).
    pub quit: u32,
    /// Assigned Select+button keyboard shortcut bits ([`pad_shortcut::Combo::bit`]).
    pub pad_shortcuts: u8,
}

/// Why a candidate button combination was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    TooFewButtons,
    TooManyButtons,
    ListFull,
    Duplicate,
    MenuCombo,
    QuitCombo,
    KeyboardShortcut,
}

impl Refusal {
    /// Plain-English explanation shown to the player.
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooFewButtons => "Hold at least 2 buttons together.",
            Self::TooManyButtons => "Use at most 4 buttons in one combination.",
            Self::ListFull => "You can save up to 16 button combinations.",
            Self::Duplicate => "That combination is already in the list.",
            Self::MenuCombo => "Already used to open the Control Center.",
            Self::QuitCombo => "Already used for the stream exit shortcut.",
            Self::KeyboardShortcut => "Already used by a keyboard shortcut.",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredEntry {
    buttons: Vec<String>,
    target: String,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u8,
    data: Vec<serde_json::Value>,
}

/// The saved list of button combinations. Unknown entries from future versions are preserved on
/// round-trip so downgrading does not drop them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PadCombos {
    entries: Vec<ComboEntry>,
    unknown: Vec<serde_json::Value>,
}

impl PadCombos {
    /// Parses what [`Self::encode`] wrote. Empty input yields an empty list.
    pub fn parse(text: &str) -> Result<Self, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(Self::default());
        }
        if trimmed.len() > MAX_BYTES {
            return Err("too large".into());
        }
        let file: StoredFile = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        if file.version != 1 {
            return Err(format!("version {}", file.version));
        }
        let mut out = Self::default();
        for raw in file.data {
            let Ok(entry) = serde_json::from_value::<StoredEntry>(raw.clone()) else {
                out.unknown.push(raw);
                continue;
            };
            let Some(target) = Target::from_key(&entry.target) else {
                out.unknown.push(raw);
                continue;
            };
            let mut mask = 0u32;
            let mut all_known = true;
            for key in &entry.buttons {
                if let Some(btn) = ComboButton::from_key(key) {
                    mask |= btn.flag();
                } else {
                    all_known = false;
                    break;
                }
            }
            if !all_known {
                out.unknown.push(raw);
                continue;
            }
            let count = mask.count_ones() as usize;
            if !(MIN_BUTTONS..=MAX_BUTTONS).contains(&count) {
                continue;
            }
            if out.entries.len() < MAX_COMBOS && !out.entries.iter().any(|e| e.buttons == mask) {
                out.entries.push(ComboEntry {
                    buttons: mask,
                    target,
                });
            }
        }
        Ok(out)
    }

    /// Parses leniently for runtime use: unreadable text behaves as an empty list.
    pub fn parse_lenient(text: &str) -> Self {
        Self::parse(text).unwrap_or_default()
    }

    /// Serializes to compact JSON, or an empty string when no entries (known or unknown) remain.
    pub fn encode(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut data: Vec<serde_json::Value> = self
            .entries
            .iter()
            .map(|entry| {
                let buttons: Vec<String> = ComboButton::DISPLAY_ORDER
                    .into_iter()
                    .filter(|b| entry.buttons & b.flag() != 0)
                    .map(|b| b.key().to_owned())
                    .collect();
                serde_json::to_value(StoredEntry {
                    buttons,
                    target: entry.target.key().to_owned(),
                })
                .expect("combo entry serializes")
            })
            .collect();
        data.extend(self.unknown.iter().cloned());
        serde_json::to_string(&StoredFile { version: 1, data })
            .expect("button combinations serialize")
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.unknown.is_empty()
    }

    pub fn entries(&self) -> &[ComboEntry] {
        &self.entries
    }

    pub fn rules(&self) -> Vec<Rule> {
        self.entries.iter().map(|e| e.rule()).collect()
    }

    /// Checks whether `buttons` (Moonlight flags) can be added given `reserved` combos.
    /// Returns the sanitized button mask on success.
    pub fn validate(&self, buttons: u32, reserved: Reserved) -> Result<u32, Refusal> {
        let mask = buttons & ALL_BUTTONS;
        let count = mask.count_ones() as usize;
        if count < MIN_BUTTONS {
            return Err(Refusal::TooFewButtons);
        }
        if count > MAX_BUTTONS {
            return Err(Refusal::TooManyButtons);
        }
        if self.entries.len() >= MAX_COMBOS {
            return Err(Refusal::ListFull);
        }
        if self.entries.iter().any(|e| e.buttons == mask) {
            return Err(Refusal::Duplicate);
        }
        // Refuse combinations that equal OR are a subset of the active Control Center or Quit
        // shortcut so a player can never lock themselves out of Nightjar's own escape chords.
        if (reserved.menu != 0 && (mask & reserved.menu) == mask)
            || (reserved.menu_also != 0 && (mask & reserved.menu_also) == mask)
        {
            return Err(Refusal::MenuCombo);
        }
        if reserved.quit != 0 && (mask & reserved.quit) == mask {
            return Err(Refusal::QuitCombo);
        }
        for shortcut in pad_shortcut::Combo::ALL {
            if reserved.pad_shortcuts & shortcut.bit() != 0 {
                let sc_mask = pad_shortcut::MOONLIGHT.select
                    | pad_shortcut::MOONLIGHT.partners[shortcut.index()];
                if mask == sc_mask {
                    return Err(Refusal::KeyboardShortcut);
                }
            }
        }
        Ok(mask)
    }

    /// Adds a validated combination to the list, refusing if preserving unknown future entries
    /// would push the serialized JSON past [`MAX_BYTES`].
    pub fn add(&mut self, buttons: u32, target: Target, reserved: Reserved) -> Result<(), Refusal> {
        let mask = self.validate(buttons, reserved)?;
        self.entries.push(ComboEntry {
            buttons: mask,
            target,
        });
        if self.encode().len() > MAX_BYTES {
            self.entries.pop();
            return Err(Refusal::ListFull);
        }
        Ok(())
    }

    /// Removes the combination at `index`. Returns true when an entry was removed.
    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.entries.len() {
            self.entries.remove(index);
            true
        } else {
            false
        }
    }
}

/// What the PC receives after the combination gate runs on one controller's physical buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Physical buttons (Moonlight flags) that continue through single-button remapping.
    pub physical: u32,
    /// Target wire button flag(s) (Moonlight flags) ORed in *after* remapping and face swap.
    pub injected: u32,
}

/// Result of one [`Gate::step`] transition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Output the PC must receive *before* the current [`Gate::output`] (e.g., flushing a waiting
    /// button before an unrelated button, or ending an early tap before a quick re-press).
    pub before: Option<Output>,
    /// Target wire flag if a combination just activated or fired as a tap on this step.
    pub activated: Option<u32>,
}

/// One physical controller's button-combination gate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    held: u32,
    /// Buttons kept hidden after [`Self::off`] until physically released.
    hidden: u32,
    /// Buttons withheld inside the [`CHORD_WINDOW_MS`] window.
    pending: u32,
    /// Physical button mask of the currently held active combination (0 if none).
    active_combo: u32,
    /// Physical button mask of a fired combination whose buttons remain hidden until all lift.
    swallowed_combo: u32,
    /// Target wire flag held down while `active_combo != 0`.
    active_target: u32,
    /// Withheld physical buttons released early and currently being tapped for [`TAP_MS`].
    tap_physical: u32,
    /// Target wire flag from a superset-waiting combo released early, tapped for [`TAP_MS`].
    tap_target: u32,
    /// Recently flushed physical buttons that still need minimum [`TAP_MS`] hold if released soon.
    passed_physical: u32,
    pending_since: u64,
    tap_since: u64,
    passed_since: u64,
}

fn exact_match(rules: &[Rule], mask: u32) -> Option<Rule> {
    if mask == 0 {
        return None;
    }
    rules.iter().copied().find(|r| r.buttons == mask)
}

fn has_strict_superset(rules: &[Rule], mask: u32) -> bool {
    mask != 0
        && rules
            .iter()
            .any(|r| (r.buttons & mask) == mask && r.buttons != mask)
}

fn is_prefix(rules: &[Rule], mask: u32) -> bool {
    mask != 0 && rules.iter().any(|r| (r.buttons & mask) == mask)
}

const fn timer_expired(now_ms: u64, since: u64, window: u64) -> bool {
    now_ms < since || now_ms >= since.saturating_add(window)
}

const fn timer_remaining(now_ms: u64, since: u64, window: u64) -> u64 {
    if now_ms < since {
        0
    } else {
        since.saturating_add(window).saturating_sub(now_ms)
    }
}

/// Union of all physical Moonlight button flags that participate in at least one rule.
pub fn member_mask(rules: &[Rule]) -> u32 {
    rules.iter().fold(0u32, |acc, r| acc | r.buttons)
}

/// Shared monotonic millisecond clock for desktop/Apple/webOS [`SdlGate`] callers.
pub fn gate_ms(at: Instant) -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    at.saturating_duration_since(start).as_millis() as u64
}

impl Gate {
    pub const fn new() -> Self {
        Self {
            held: 0,
            hidden: 0,
            pending: 0,
            active_combo: 0,
            swallowed_combo: 0,
            active_target: 0,
            tap_physical: 0,
            tap_target: 0,
            passed_physical: 0,
            pending_since: 0,
            tap_since: 0,
            passed_since: 0,
        }
    }

    /// Creates a gate for a controller already holding `held` (which the PC already sees).
    pub const fn holding(held: u32) -> Self {
        Self {
            held: held & ALL_BUTTONS,
            ..Self::new()
        }
    }

    /// True when nothing is pending, active, swallowed, tapped or hidden.
    pub const fn idle(&self) -> bool {
        self.hidden == 0
            && self.pending == 0
            && self.active_combo == 0
            && self.swallowed_combo == 0
            && self.tap_physical == 0
            && self.tap_target == 0
    }

    /// Current output for the PC given `held` physical Moonlight button flags.
    pub const fn output(&self, held: u32) -> Output {
        let held = held & ALL_BUTTONS;
        let blocked = self.hidden | self.pending | self.active_combo | self.swallowed_combo;
        let physical = (held & !blocked) | self.tap_physical;
        let injected = if self.active_combo != 0 {
            self.active_target
        } else {
            0
        } | self.tap_target;
        Output { physical, injected }
    }

    /// Advances the gate to physical buttons `held` at `now_ms`.
    pub fn step(&mut self, held: u32, rules: &[Rule], now_ms: u64) -> Step {
        let held = held & ALL_BUTTONS;
        let mut out = Step::default();

        // A timer that ran late settles before this change so the PC sees it in order.
        if self.tick(rules, now_ms) && held != self.held {
            out.before = Some(self.output(self.held));
        }

        let before = std::mem::replace(&mut self.held, held);
        let pressed = held & !before;
        let released = before & !held;

        self.hidden &= held;

        // Protect recently flushed buttons against too-short releases (< TAP_MS).
        if self.passed_physical != 0 {
            if timer_expired(now_ms, self.passed_since, TAP_MS) {
                self.passed_physical = 0;
            } else {
                let short_release = released & self.passed_physical;
                if short_release != 0 {
                    if self.tap_physical == 0 && self.tap_target == 0 {
                        self.tap_since = self.passed_since;
                    }
                    self.tap_physical |= short_release;
                }
                self.passed_physical &= held;
            }
        }

        // Quick double press: if a tapped button is pressed again within TAP_MS, end its tap first
        // in a leading report so the game sees the release before the fresh press.
        if self.tap_physical & pressed != 0 {
            let re_pressed = self.tap_physical & pressed;
            self.tap_physical &= !re_pressed;
            let mut prev = self.output(before);
            prev.physical &= !re_pressed;
            out.before = Some(prev);
        }

        // Active combination lifts as soon as the first member is released, while all members stay
        // swallowed until every one of them is up.
        if self.active_combo != 0 && (held & self.active_combo) != self.active_combo {
            self.active_combo = 0;
            self.active_target = 0;
        }
        if self.swallowed_combo != 0 && (held & self.swallowed_combo) == 0 {
            self.swallowed_combo = 0;
        }

        let pressed_free = pressed & !self.swallowed_combo & !self.hidden;

        if self.pending != 0 {
            if released & self.pending != 0 {
                if let Some(rule) = exact_match(rules, self.pending) {
                    // Superset-waiting combo released before the longer combo arrived: tap target.
                    self.swallowed_combo |= self.pending;
                    if (held & self.swallowed_combo) == 0 {
                        self.swallowed_combo = 0;
                    }
                    self.tap_target |= rule.target;
                    self.tap_since = now_ms;
                    self.pending = 0;
                    out.activated = Some(rule.target);
                    if pressed_free != 0 {
                        out.before = Some(self.output(before & held));
                    }
                } else {
                    // Incomplete pending buttons: released ones tap, still-held ones pass through.
                    let pending_released = released & self.pending;
                    let pending_kept = self.pending & held;
                    self.pending = 0;
                    if pending_released != 0 {
                        self.tap_physical |= pending_released;
                        self.tap_since = now_ms;
                    }
                    if pending_kept != 0 {
                        self.passed_physical |= pending_kept;
                        self.passed_since = now_ms;
                    }
                    if pressed_free != 0 {
                        out.before = Some(self.output(before & held));
                    }
                }
            } else if pressed_free != 0 {
                let candidate = self.pending | pressed_free;
                if is_prefix(rules, candidate) {
                    if let Some(rule) = exact_match(rules, candidate)
                        && !has_strict_superset(rules, candidate)
                    {
                        self.activate(rule, &mut out);
                    } else {
                        self.pending = candidate;
                        self.pending_since = now_ms;
                    }
                    return out;
                }
                // New press cannot extend pending: settle pending first in a leading report.
                self.settle_pending(rules, now_ms, Some(&mut out));
                out.before = Some(self.output(before & held));
            }
        }

        // Start a fresh pending chord when idle (while a combo is active, non-swallowed buttons
        // pass straight through so Guide chords like Guide+RB have zero delay).
        if self.pending == 0 && self.active_combo == 0 && pressed_free != 0 && !rules.is_empty() {
            if let Some(rule) = exact_match(rules, pressed_free)
                && !has_strict_superset(rules, pressed_free)
            {
                self.activate(rule, &mut out);
            } else if is_prefix(rules, pressed_free) {
                self.pending = pressed_free;
                self.pending_since = now_ms;
            }
        }

        out
    }

    fn activate(&mut self, rule: Rule, out: &mut Step) {
        self.pending = 0;
        self.active_combo = rule.buttons;
        self.swallowed_combo |= rule.buttons;
        self.active_target = rule.target;
        self.tap_target &= !rule.target;
        out.activated = Some(rule.target);
    }

    fn settle_pending(&mut self, rules: &[Rule], now_ms: u64, out: Option<&mut Step>) {
        if let Some(rule) = exact_match(rules, self.pending) {
            self.pending = 0;
            self.active_combo = rule.buttons;
            self.swallowed_combo |= rule.buttons;
            self.active_target = rule.target;
            self.tap_target &= !rule.target;
            if let Some(step) = out {
                step.activated = Some(rule.target);
            }
        } else {
            let kept = self.pending & self.held;
            self.pending = 0;
            if kept != 0 {
                self.passed_physical |= kept;
                self.passed_since = now_ms;
            }
        }
    }

    /// Something outside the button mask was pressed (e.g. a trigger pulled past
    /// [`pad_shortcut::trigger_pulled`]): settles any pending buttons so they reach the PC first.
    /// Returns `true` when [`Self::output`] changed and must be sent before the trigger/button.
    pub fn pass_on(&mut self, rules: &[Rule], now_ms: u64) -> bool {
        if self.pending == 0 {
            return false;
        }
        self.settle_pending(rules, now_ms, None);
        true
    }

    /// Expires pending chord windows or tap holds that are due at `now_ms`.
    /// Returns `true` when [`Self::output`] changed and the PC must be updated.
    pub fn tick(&mut self, rules: &[Rule], now_ms: u64) -> bool {
        let mut changed = false;
        if (self.tap_physical | self.tap_target) != 0
            && timer_expired(now_ms, self.tap_since, TAP_MS)
        {
            self.tap_physical = 0;
            self.tap_target = 0;
            changed = true;
        }
        if self.pending != 0 && timer_expired(now_ms, self.pending_since, CHORD_WINDOW_MS) {
            self.settle_pending(rules, now_ms, None);
            changed = true;
        }
        changed
    }

    /// Milliseconds until [`Self::tick`] has work to do, or `None` when no timer is armed.
    pub fn due_in(&self, now_ms: u64) -> Option<u64> {
        let pending_due = (self.pending != 0)
            .then(|| timer_remaining(now_ms, self.pending_since, CHORD_WINDOW_MS));
        let tap_due = ((self.tap_physical | self.tap_target) != 0)
            .then(|| timer_remaining(now_ms, self.tap_since, TAP_MS));
        match (pending_due, tap_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// The controller is no longer sending to the game (menu opened, focus lost, wheel open,
    /// controller mouse enabled, or disconnect). Always releases any active/tapped target, and
    /// hides any still-held pending/combo buttons until they are physically let go.
    /// Returns `true` when [`Self::output`] changed (e.g. an active target OR an in-flight tap
    /// lifted) so the caller sends an updated packet.
    pub fn off(&mut self, held: u32) -> bool {
        let held = held & ALL_BUTTONS;
        let before = self.output(held);
        self.hidden |= self.pending | self.active_combo | self.swallowed_combo;
        self.hidden &= held;
        self.pending = 0;
        self.active_combo = 0;
        self.swallowed_combo = 0;
        self.active_target = 0;
        self.tap_physical = 0;
        self.tap_target = 0;
        self.passed_physical = 0;
        self.held = held;
        self.output(held) != before
    }

    /// Packs the gate into 15 ints for JNI callers (Android).
    pub const fn pack(&self) -> [u32; 15] {
        [
            self.held,
            self.hidden,
            self.pending,
            self.active_combo,
            self.swallowed_combo,
            self.active_target,
            self.tap_physical,
            self.tap_target,
            self.passed_physical,
            self.pending_since as u32,
            (self.pending_since >> 32) as u32,
            self.tap_since as u32,
            (self.tap_since >> 32) as u32,
            self.passed_since as u32,
            (self.passed_since >> 32) as u32,
        ]
    }

    /// Unpacks what [`Self::pack`] wrote.
    pub const fn unpack(raw: [u32; 15]) -> Self {
        Self {
            held: raw[0],
            hidden: raw[1],
            pending: raw[2],
            active_combo: raw[3],
            swallowed_combo: raw[4],
            active_target: raw[5],
            tap_physical: raw[6],
            tap_target: raw[7],
            passed_physical: raw[8],
            pending_since: (raw[9] as u64) | ((raw[10] as u64) << 32),
            tap_since: (raw[11] as u64) | ((raw[12] as u64) << 32),
            passed_since: (raw[13] as u64) | ((raw[14] as u64) << 32),
        }
    }
}

/// Shared SDL-bitmask wrapper around [`Gate`] for SDL3 (`desktop-media`), direct SC26 HID, and
/// LG webOS (`webos`), keeping time conversion, SDL↔Moonlight translation, and `off` change
/// detection in one place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SdlGate {
    gate: Gate,
}

impl SdlGate {
    pub fn holding_sdl(held_sdl: u32) -> Self {
        Self {
            gate: Gate::holding(sdl_mask_to_moonlight(held_sdl)),
        }
    }

    /// Creates a gate lazily once rules exist; drops it when no rules remain.
    pub fn watch(slot: &mut Option<Self>, enabled: bool, held_sdl: u32) {
        if enabled {
            slot.get_or_insert_with(|| Self::holding_sdl(held_sdl));
        } else {
            *slot = None;
        }
    }

    /// Visible `(physical_sdl, injected_ml)` for `raw_sdl`.
    pub fn visible_sdl(&self, raw_sdl: u32) -> (u32, u32) {
        let out = self.gate.output(sdl_mask_to_moonlight(raw_sdl));
        (moonlight_mask_to_sdl(out.physical), out.injected)
    }

    /// Steps the gate for `raw_sdl`; returns an optional leading `(physical_sdl, injected_ml)`
    /// report that must be sent first.
    pub fn step_sdl(
        &mut self,
        raw_sdl: u32,
        rules: &[Rule],
        here: bool,
        now: Instant,
    ) -> Option<(u32, u32)> {
        let ml = sdl_mask_to_moonlight(raw_sdl);
        if here {
            let step = self.gate.step(ml, rules, gate_ms(now));
            step.before
                .map(|b| (moonlight_mask_to_sdl(b.physical), b.injected))
        } else {
            self.gate.off(ml);
            None
        }
    }

    /// Flushes any pending buttons on a trigger pull or outside input; returns `true` if a leading
    /// report should be sent before the trigger/input.
    pub fn pass_on(&mut self, rules: &[Rule], here: bool, now: Instant) -> bool {
        here && self.gate.pass_on(rules, gate_ms(now))
    }

    /// Advances due timers; returns `true` when output changed.
    pub fn tick(&mut self, rules: &[Rule], now: Instant) -> bool {
        self.gate.tick(rules, gate_ms(now))
    }

    /// Releases any active target or tap and hides held combo buttons; returns `true` when the
    /// visible output changed and the PC must be updated (covers both `injected` and `tap_physical`).
    pub fn off_sdl(&mut self, raw_sdl: u32) -> bool {
        self.gate.off(sdl_mask_to_moonlight(raw_sdl))
    }

    /// Time until the next pending/tap deadline, or `None` when idle.
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        self.gate.due_in(gate_ms(now)).map(Duration::from_millis)
    }

    /// True when any chord window or tap timer is armed.
    pub fn waiting(&self) -> bool {
        self.gate.due_in(0).is_some()
    }
}

#[cfg(test)]
#[path = "pad_combo_tests.rs"]
mod tests;
