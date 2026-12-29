//! SDL3 and `nightjar-core` input runtime helpers for `nightjar-desktop-config::shortcuts`:
//! scancode lookup, keyboard-layout key naming, modifier masks, hotkey dispatch and chord press/release.

pub use nightjar_core::input::shortcuts::{Held, Playback, press, release};
use sdl3_sys::everything::*;

use crate::shortcuts::{
    self, hotkey_table, Action, Button, Chord, Key, Scope,
};
use nightjar_policy::shortcuts as policy;

/// Registers this runtime's SDL keyboard-layout character resolver with `nightjar-desktop-config::shortcuts`.
pub fn register_hooks() {
    shortcuts::register_layout_char_hook(layout_char_for_vk);
}

/// Extension methods on [`Key`] requiring SDL scancode / keymap inspection.
pub trait KeySdlExt {
    /// The physical key SDL reports (stream chords are positional, as the PC's keys are).
    fn scancode(self) -> Option<SDL_Scancode>;
}

impl KeySdlExt for Key {
    fn scancode(self) -> Option<SDL_Scancode> {
        Some(match self {
            Key::Tab => SDL_SCANCODE_TAB,
            Key::N => SDL_SCANCODE_N,
            Key::F => SDL_SCANCODE_F,
            Key::F1 => SDL_SCANCODE_F1,
            Key::F2 => SDL_SCANCODE_F2,
            Key::F10 => SDL_SCANCODE_F10,
            Key::F11 => SDL_SCANCODE_F11,
            Key::F12 => SDL_SCANCODE_F12,
            Key::Zero => SDL_SCANCODE_0,
            Key::Escape => SDL_SCANCODE_ESCAPE,
            Key::Enter => SDL_SCANCODE_RETURN,
            Key::Delete => SDL_SCANCODE_DELETE,
            // The first scancode that sends this key to the PC.
            Key::Vk(code) => {
                return (0..SDL_SCANCODE_COUNT.0)
                    .map(SDL_Scancode)
                    .find(|s| crate::keymap::virtual_key(*s, true).is_some_and(|(vk, _)| vk == code));
            }
            // Where these sit depends on the layout; the launcher reads them from egui.
            Key::Question | Key::Plus | Key::Minus | Key::Arrows => return None,
        })
    }
}

/// Resolves the character printed on the active keyboard layout at `vk`'s physical key position.
pub fn layout_char_for_vk(vk: u16) -> Option<char> {
    let scancode = Key::Vk(vk).scancode()?;
    keycode_character(layout_keycode(scancode))
}

/// The character an SDL keycode stands for; none for a key that doesn't print, or a dead key's
/// accent that would have nothing to sit on.
fn keycode_character(keycode: SDL_Keycode) -> Option<char> {
    if keycode.0 & (SDLK_SCANCODE_MASK.0 | SDLK_EXTENDED_MASK.0) != 0 {
        return None;
    }
    char::from_u32(keycode.0)
        .filter(|c| !c.is_control() && !c.is_whitespace() && !matches!(*c, '\u{0300}'..='\u{036F}'))
}

#[cfg(not(any(test, feature = "test-support")))]
fn layout_keycode(scancode: SDL_Scancode) -> SDL_Keycode {
    // SAFETY: only reads SDL's current keymap, and takes any scancode.
    unsafe { SDL_GetKeyFromScancode(scancode, SDL_KMOD_NONE, true) }
}

/// Extension methods on [`Chord`] for SDL modifier checks.
pub trait ChordSdlExt {
    /// Whether SDL's modifier state holds this chord's modifiers (more may be held).
    fn held(self, mods: SDL_Keymod) -> bool;
}

impl ChordSdlExt for Chord {
    fn held(self, mods: SDL_Keymod) -> bool {
        let has = |flag: SDL_Keymod| mods.0 & flag.0 != 0;
        let ctrl_ok = !self.ctrl
            || has(SDL_KMOD_CTRL)
            || (self.command
                && cfg!(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "tvos"
                ))
                && has(SDL_KMOD_GUI));
        ctrl_ok && (!self.alt || has(SDL_KMOD_ALT)) && (!self.shift || has(SDL_KMOD_SHIFT))
    }
}

/// Extension methods on [`Button`] for converting SDL gamepad buttons.
pub trait ButtonSdlExt {
    fn from_sdl(button: SDL_GamepadButton) -> Option<Button>;
}

impl ButtonSdlExt for Button {
    fn from_sdl(button: SDL_GamepadButton) -> Option<Button> {
        Some(match button {
            SDL_GAMEPAD_BUTTON_SOUTH => Button::South,
            SDL_GAMEPAD_BUTTON_EAST => Button::East,
            SDL_GAMEPAD_BUTTON_WEST => Button::West,
            SDL_GAMEPAD_BUTTON_NORTH => Button::North,
            SDL_GAMEPAD_BUTTON_START => Button::Start,
            SDL_GAMEPAD_BUTTON_BACK => Button::Back,
            SDL_GAMEPAD_BUTTON_LEFT_SHOULDER => Button::LeftShoulder,
            SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER => Button::RightShoulder,
            SDL_GAMEPAD_BUTTON_DPAD_UP
            | SDL_GAMEPAD_BUTTON_DPAD_DOWN
            | SDL_GAMEPAD_BUTTON_DPAD_LEFT
            | SDL_GAMEPAD_BUTTON_DPAD_RIGHT => Button::DPad,
            _ => return None,
        })
    }
}

/// The modifiers SDL reports held, in the input packets' bits (Shift 1, Ctrl 2, Alt 4, Windows 8).
fn modifier_bits(mods: SDL_Keymod) -> u8 {
    let has = |flag: SDL_Keymod| mods.0 & flag.0 != 0;
    [
        (SDL_KMOD_SHIFT, 0x01),
        (SDL_KMOD_CTRL, 0x02),
        (SDL_KMOD_ALT, 0x04),
        (SDL_KMOD_GUI, 0x08),
    ]
    .into_iter()
    .filter(|(flag, _)| has(*flag))
    .fold(0, |mask, (_, bit)| mask | bit)
}

/// A consumed digit must not type with the trigger modifiers still held on the host.
#[derive(Default)]
pub(crate) struct MacroHotkey(Option<Box<shortcuts::Shortcut>>);

impl MacroHotkey {
    pub fn queue_macro(
        &mut self,
        shortcut: Option<&shortcuts::Shortcut>,
        ready: bool,
        playing: bool,
    ) -> bool {
        if !ready || (shortcut.is_none() && self.0.is_none() && !playing) {
            return false;
        }
        self.0 = shortcut.cloned().map(Box::new);
        true
    }

    pub fn finish_macro_hotkey(&mut self, mods: SDL_Keymod) -> Option<Box<shortcuts::Shortcut>> {
        if mods.0 & (SDL_KMOD_SHIFT.0 | SDL_KMOD_CTRL.0 | SDL_KMOD_ALT.0) == 0 {
            self.0.take()
        } else {
            None
        }
    }
}

/// Numbered macro hotkeys pass through the event loop so configured stream actions win.
pub fn macro_digit(scancode: SDL_Scancode, mods: SDL_Keymod) -> Option<usize> {
    if modifier_bits(mods) != 7 { return None; }
    match scancode {
        _ if (SDL_SCANCODE_1.0..=SDL_SCANCODE_9.0).contains(&scancode.0) => Some((scancode.0 - SDL_SCANCODE_1.0 + 1) as usize),
        SDL_SCANCODE_0 => Some(0),
        _ => None,
    }
}

/// The stream hotkey a key press does: its key with exactly the chord's modifiers held.
fn hotkey_action(scancode: SDL_Scancode, mods: SDL_Keymod) -> Option<Action> {
    let (vk, _) = crate::keymap::virtual_key(scancode, true)?;
    // Either Enter does an Enter shortcut.
    let code = (modifier_bits(mods), vk & 0xFF);
    hotkey_table()
        .into_iter()
        .find(|(c, _)| *c == code)
        .map(|(_, action)| action)
}

/// Whether `chord` matches `mods` in `scope`. Inside a stream, `KEYS` entries require exact
/// modifier bits so modified chords like `Ctrl+Alt+Shift+F12` pass through to the host.
fn chord_matches(scope: Scope, chord: Chord, mods: SDL_Keymod) -> bool {
    if scope == Scope::Stream {
        let want = u8::from(chord.shift)
            | (u8::from(chord.ctrl) << 1)
            | (u8::from(chord.alt) << 2);
        modifier_bits(mods) == want
    } else {
        chord.held(mods)
    }
}

/// What a key press does in `scope`, by its physical key and the modifiers held.
pub fn key_action(scope: Scope, scancode: SDL_Scancode, mods: SDL_Keymod) -> Option<Action> {
    if scope == Scope::Stream
        && let Some(action) = hotkey_action(scancode, mods)
    {
        return Some(action);
    }
    shortcuts::KEYS
        .iter()
        .filter(|b| b.scope.covers(scope))
        .find(|b| {
            b.chords
                .iter()
                .any(|c| c.key.scancode() == Some(scancode) && chord_matches(scope, *c, mods))
        })
        .map(|b| b.action)
}

/// A key pressed while a hotkey is recorded, in nightjar-policy's names.
pub fn recorded_keys(scancode: SDL_Scancode, mods: SDL_Keymod) -> Option<Vec<String>> {
    let (vk, _) = crate::keymap::virtual_key(scancode, true)?;
    let vk = vk & 0xFF;
    if policy::is_modifier(&policy::try_key_name(vk)?) {
        return None;
    }
    let held = modifier_bits(mods);
    let mut keys: Vec<String> = [(0x02, "CTRL"), (0x04, "ALT"), (0x01, "SHIFT"), (0x08, "WIN")]
        .into_iter()
        .filter(|(bit, _)| held & bit != 0)
        .map(|(_, name)| name.to_string())
        .collect();
    keys.push(policy::try_key_name(vk)?);
    Some(keys)
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static LAYOUT: std::cell::Cell<&'static [(SDL_Scancode, SDL_Keycode)]> = const { std::cell::Cell::new(&[]) };
}

/// Sets this test thread's layout: the keys that differ from QWERTY.
#[cfg(any(test, feature = "test-support"))]
pub fn use_layout(keys: &'static [(SDL_Scancode, SDL_Keycode)]) {
    LAYOUT.with(|layout| layout.set(keys));
    shortcuts::set_test_layout_char_hook(Some(layout_char_for_vk));
}

#[cfg(any(test, feature = "test-support"))]
fn layout_keycode(scancode: SDL_Scancode) -> SDL_Keycode {
    let qwerty = || {
        crate::keymap::virtual_key(scancode, true)
            .and_then(|(vk, _)| shortcuts::qwerty_character(vk))
            .map_or(SDLK_UNKNOWN, |c| SDL_Keycode(c as u32))
    };
    LAYOUT.with(|layout| {
        layout
            .get()
            .iter()
            .find(|(place, _)| *place == scancode)
            .map_or_else(qwerty, |(_, keycode)| *keycode)
    })
}

#[cfg(test)]
mod tests;
