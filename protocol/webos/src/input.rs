//! Turns the TV's input into what the PC gets: keys (by SDL scancode, so the layout is the PC's)
//! become Windows virtual keys and the Magic Remote's pointer becomes an absolute mouse (game
//! controllers are `pads.rs`). Outside a stream the same events move the
//! focus of Nightjar's own screens ([`Nav`]).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use nightjar_core::input::packets::{KEYPAD_ENTER, modifier, mouse_button};
use nightjar_desktop_ui::input_source::InputSource;

use crate::sdl::{self, Key, pad};

/// Windows virtual key for Escape (forwarded when webOS maps USB Esc to Back).
pub const VK_ESCAPE: u16 = 0x1B;

/// The remote's keys as LG's SDL reports them (SDL_SCANCODE_WEBOS_*), and SDL's own AC Back.
const SCANCODE_WEBOS_BACK: i32 = 482;
/// Exit (a long press of Back on the Magic Remote).
pub const SCANCODE_WEBOS_EXIT: i32 = 505;
const SCANCODE_AC_BACK: i32 = 270;
const SCANCODE_WEBOS_RED: i32 = 486;
const SCANCODE_WEBOS_GREEN: i32 = 487;
const SCANCODE_WEBOS_YELLOW: i32 = 488;
const SCANCODE_WEBOS_BLUE: i32 = 489;

/// What a key, button or stick means on Nightjar's own screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    /// A screen's options (gamepad Y or Start, the remote's red key).
    Menu,
    Digit(u8),
    Dot,
    Delete,
}

const SCANCODE_MASK: i32 = 0x4000_0000;

/// The key's SDL scancode as its keycode gives it. LG's own SDL reports the remote's keys
/// reliably by keycode, not always by scancode (moonlight-tv navigates by keycode too); a
/// keycode without a scancode equivalent falls back to the event's scancode.
fn keycode_position(key: &Key) -> i32 {
    let k = key.keycode;
    if k & SCANCODE_MASK != 0 {
        return k & !SCANCODE_MASK;
    }
    match k {
        0x0D => 40,
        0x1B => 41,
        0x08 => 42,
        0x09 => 43,
        0x20 => 44,
        0x7F => 76,
        0x30 => 39,
        0x31..=0x39 => 30 + (k - 0x31),
        0x61..=0x7A => 4 + (k - 0x61),
        0x2D => 45,
        0x3D => 46,
        0x5B => 47,
        0x5D => 48,
        0x5C => 49,
        0x3B => 51,
        0x27 => 52,
        0x60 => 53,
        0x2C => 54,
        0x2E => 55,
        0x2F => 56,
        _ => key.scancode,
    }
}

fn is_back_position(position: i32) -> bool {
    matches!(position, SCANCODE_WEBOS_BACK | SCANCODE_AC_BACK)
}

pub fn is_back_key(key: &Key) -> bool {
    is_back_position(keycode_position(key)) || is_back_position(key.scancode)
}

pub fn is_exit_key(key: &Key) -> bool {
    keycode_position(key) == SCANCODE_WEBOS_EXIT || key.scancode == SCANCODE_WEBOS_EXIT
}

fn is_red_key(key: &Key) -> bool {
    keycode_position(key) == SCANCODE_WEBOS_RED || key.scancode == SCANCODE_WEBOS_RED
}

/// Nightjar's default keyboard chord to open the Control Center (`Ctrl+Alt+Shift+Tab`),
/// matching Desktop and Android so keyboard-only TV users can always reach the menu.
pub fn is_menu_chord(key: &Key) -> bool {
    let all_mods = (key.modifiers & sdl::KMOD_CTRL != 0)
        && (key.modifiers & sdl::KMOD_ALT != 0)
        && (key.modifiers & sdl::KMOD_SHIFT != 0);
    all_mods && (keycode_position(key) == 43 || key.scancode == 43)
}

/// The device a key press says is in the hand. SDL gives the remote's keys and a USB keyboard's no
/// id of their own, so only a key the other lacks tells them apart: a letter, Tab or Ctrl is a
/// keyboard's, a coloured key or Exit the remote's. Arrows, OK, Back and the digits are on both and
/// leave `before`.
pub fn key_device(key: &Key, before: InputSource) -> InputSource {
    match keycode_position(key) {
        4..=29 | 41 | 43 | 45..=49 | 51..=54 | 56..=69 | 224..=231 => InputSource::Keyboard,
        SCANCODE_WEBOS_RED..=SCANCODE_WEBOS_BLUE | SCANCODE_WEBOS_EXIT => InputSource::Remote,
        _ => before,
    }
}

/// How long OK is held before it opens the options, as on Android TV and Apple TV.
pub const HOLD_OK: Duration = Duration::from_millis(500);

/// An OK held down on something with options: let go of early it chooses it, held it opens them.
#[derive(Default)]
pub struct HeldOk(Option<Instant>);

impl HeldOk {
    pub fn press(&mut self, now: Instant) {
        self.0 = Some(now);
    }

    /// OK was let go of: whether it was a short press, which chooses.
    pub fn release(&mut self) -> bool {
        self.0.take().is_some()
    }

    /// Another key, screen or app came between.
    pub fn forget(&mut self) {
        self.0 = None;
    }

    /// Whether the options open now, once a press.
    pub fn due(&mut self, now: Instant) -> bool {
        let due = self.until().is_some_and(|until| now >= until);
        if due {
            self.0 = None;
        }
        due
    }

    /// When the options open while OK stays down.
    pub fn until(&self) -> Option<Instant> {
        self.0.map(|since| since + HOLD_OK)
    }
}

fn nav_for_position(position: i32) -> Option<Nav> {
    Some(match position {
        SCANCODE_WEBOS_BACK | SCANCODE_AC_BACK | SCANCODE_WEBOS_EXIT | 41 => Nav::Back,
        82 => Nav::Up,
        81 => Nav::Down,
        80 => Nav::Left,
        79 => Nav::Right,
        40 | 88 | 44 => Nav::Ok,
        SCANCODE_WEBOS_RED | SCANCODE_WEBOS_GREEN | SCANCODE_WEBOS_YELLOW | SCANCODE_WEBOS_BLUE => {
            Nav::Menu
        }
        58 | 101 => Nav::Menu,
        42 | 76 => Nav::Delete,
        55 | 99 => Nav::Dot,
        30..=38 => Nav::Digit((position - 29) as u8),
        39 => Nav::Digit(0),
        89..=97 => Nav::Digit((position - 88) as u8),
        98 => Nav::Digit(0),
        _ => return None,
    })
}

pub fn nav_for_key(key: &Key) -> Option<Nav> {
    nav_for_position(keycode_position(key)).or_else(|| nav_for_position(key.scancode))
}

/// The Windows virtual key for a key pressed during a stream: printable keys by scancode, so the
/// PC's own layout applies; everything else by keycode, as LG's SDL reports it.
pub fn virtual_key_for(key: &Key) -> Option<u16> {
    if key.keycode & SCANCODE_MASK != 0 {
        return virtual_key(key.keycode & !SCANCODE_MASK).or_else(|| virtual_key(key.scancode));
    }
    virtual_key(key.scancode).or_else(|| virtual_key(keycode_position(key)))
}

/// A key the TV's on-screen keyboard also sends as text (letters, digits, space, signs) when
/// pressed on a USB keyboard without Ctrl, Alt or the Windows key: while that keyboard is up
/// during a stream its text reaches the PC, so the key itself would type it twice.
pub fn types_text(key: &Key) -> bool {
    if key.modifiers & (crate::sdl::KMOD_CTRL | crate::sdl::KMOD_ALT | crate::sdl::KMOD_GUI) != 0 {
        return false;
    }
    matches!(
        virtual_key_for(key),
        Some(0x20 | 0x30..=0x39 | 0x41..=0x5A | 0xBA..=0xC0 | 0xDB..=0xDE)
    )
}

/// What a key does during a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKey {
    /// This virtual key goes down or up on the PC.
    Send(u16),
    /// This mouse button goes down or up on the PC.
    Mouse(u8),
    CloseKeyboard,
    OpenMenu,
    Nothing,
}

/// What `key` does during a stream, with the TV's on-screen keyboard up or not; Back is the PC's
/// Escape with `sends_back`. `held` are the keys down on the PC: a release goes there for each of
/// them and no other. By then Ctrl may be up again or the keyboard open, which say what a press
/// means and nothing about a release.
pub fn stream_key(
    key: &Key,
    down: bool,
    keyboard_up: bool,
    sends_back: bool,
    held: &mut BTreeSet<u16>,
) -> StreamKey {
    if is_red_key(key) {
        // The Magic Remote's pointer only has a left button.
        return if key.repeat {
            StreamKey::Nothing
        } else {
            StreamKey::Mouse(mouse_button::RIGHT)
        };
    }
    let back = is_back_key(key);
    // SDL-webOS delivers a USB keyboard's Esc and the remote's Back alike, with no device id.
    let vk = if back {
        Some(VK_ESCAPE)
    } else {
        virtual_key_for(key)
    };
    if !down {
        return vk
            .filter(|vk| held.remove(vk))
            .map_or(StreamKey::Nothing, StreamKey::Send);
    }
    // A held key repeats: only its first press closes or opens something.
    let once = |does| if key.repeat { StreamKey::Nothing } else { does };
    if keyboard_up && back {
        // Back closes the keyboard, not the stream: the Control Center stays shut.
        return once(StreamKey::CloseKeyboard);
    }
    if keyboard_up && types_text(key) {
        // Its text arrives as TEXTINPUT; Backspace, Enter and shortcuts stay keys.
        return StreamKey::Nothing;
    }
    // Long-press Back (Exit) or Ctrl+Alt+Shift+Tab always opens the Control Center.
    if is_exit_key(key) || is_menu_chord(key) || (back && !sends_back) {
        return once(StreamKey::OpenMenu);
    }
    let Some(vk) = vk else {
        return StreamKey::Nothing;
    };
    held.insert(vk);
    StreamKey::Send(vk)
}

pub fn nav_for_button(button: u8, swap_face_buttons: bool) -> Option<Nav> {
    let (ok, back) = if swap_face_buttons {
        (pad::B, pad::A)
    } else {
        (pad::A, pad::B)
    };
    Some(match button {
        b if b == ok => Nav::Ok,
        b if b == back || b == pad::BACK => Nav::Back,
        pad::Y | pad::START => Nav::Menu,
        pad::DPAD_UP => Nav::Up,
        pad::DPAD_DOWN => Nav::Down,
        pad::DPAD_LEFT => Nav::Left,
        pad::DPAD_RIGHT => Nav::Right,
        _ => return None,
    })
}

/// LT and RT while the Control Center is open: one tab step for each trigger pull, with hysteresis
/// so a held or half-released trigger never double-steps.
#[derive(Default)]
pub struct Triggers {
    held: [bool; 2],
}

impl Triggers {
    /// Past this a trigger counts as pulled.
    pub const PULLED: i16 = 16_000;
    /// Under this it was let go, and the next pull counts again.
    pub const RELEASED: i16 = 8_000;

    /// Seeds trigger state when the Control Center opens so an already-pulled trigger must be
    /// released before stepping.
    pub fn prime(&mut self, held: [bool; 2]) {
        self.held = held;
    }

    /// The left (`right = false`) or right (`right = true`) trigger now reads `value`:
    /// `Some(forward)` the moment it crosses [`Self::PULLED`].
    pub fn pull(&mut self, right: bool, value: i16) -> Option<bool> {
        let held = &mut self.held[usize::from(right)];
        if !*held && value > Self::PULLED {
            *held = true;
            return Some(right);
        }
        if value < Self::RELEASED {
            *held = false;
        }
        None
    }
}

/// A Windows virtual key for an SDL scancode, as moonlight-qt maps them.
fn virtual_key(scancode: i32) -> Option<u16> {
    Some(match scancode {
        4..=29 => 0x41 + (scancode - 4) as u16,
        30..=38 => 0x31 + (scancode - 30) as u16,
        39 => 0x30,
        40 => 0x0D,
        41 => VK_ESCAPE,
        42 => 0x08,
        43 => 0x09,
        44 => 0x20,
        45 => 0xBD,
        46 => 0xBB,
        47 => 0xDB,
        48 => 0xDD,
        49 => 0xDC,
        51 => 0xBA,
        52 => 0xDE,
        53 => 0xC0,
        54 => 0xBC,
        55 => 0xBE,
        56 => 0xBF,
        57 => 0x14,
        58..=69 => 0x70 + (scancode - 58) as u16,
        70 => 0x2C,
        71 => 0x91,
        72 => 0x13,
        73 => 0x2D,
        74 => 0x24,
        75 => 0x21,
        76 => 0x2E,
        77 => 0x23,
        78 => 0x22,
        79 => 0x27,
        80 => 0x25,
        81 => 0x28,
        82 => 0x26,
        83 => 0x90,
        84 => 0x6F,
        85 => 0x6A,
        86 => 0x6D,
        87 => 0x6B,
        88 => KEYPAD_ENTER,
        89..=97 => 0x61 + (scancode - 89) as u16,
        98 => 0x60,
        99 => 0x6E,
        100 => 0xE2,
        101 => 0x5D,
        127 => 0xAD,
        128 => 0xAF,
        129 => 0xAE,
        224 => 0xA2,
        225 => 0xA0,
        226 => 0xA4,
        227 => 0x5B,
        228 => 0xA3,
        229 => 0xA1,
        230 => 0xA5,
        231 => 0x5C,
        258 => 0xB0,
        259 => 0xB1,
        260 => 0xB2,
        261 => 0xB3,
        262 => 0xAD,
        _ => return None,
    })
}

pub fn modifiers(sdl_mods: u16) -> u8 {
    let mut m = 0;
    if sdl_mods & sdl::KMOD_SHIFT != 0 {
        m |= modifier::SHIFT;
    }
    if sdl_mods & sdl::KMOD_CTRL != 0 {
        m |= modifier::CTRL;
    }
    if sdl_mods & sdl::KMOD_ALT != 0 {
        m |= modifier::ALT;
    }
    if sdl_mods & sdl::KMOD_GUI != 0 {
        m |= modifier::META;
    }
    m
}

/// Mouse speed for a captured mouse. What a move leaves over goes into the next one, so a slow
/// hand still moves the pointer below 100%.
#[derive(Clone, Copy, Debug)]
pub struct MouseSpeed {
    percent: i64,
    /// Left over, in hundredths of a step.
    rest: (i64, i64),
}

impl Default for MouseSpeed {
    fn default() -> Self {
        Self::new(100)
    }
}

impl MouseSpeed {
    pub fn new(percent: u32) -> Self {
        Self {
            percent: i64::from(percent.clamp(25, 400)),
            rest: (0, 0),
        }
    }

    pub fn scale(&mut self, xrel: i32, yrel: i32) -> (i16, i16) {
        let percent = self.percent;
        let step = |rel: i32, rest: &mut i64| {
            let hundredths = i64::from(rel) * percent + *rest;
            *rest = hundredths % 100;
            (hundredths / 100).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
        };
        (step(xrel, &mut self.rest.0), step(yrel, &mut self.rest.1))
    }
}

pub type MouseButtons = std::collections::BTreeMap<u8, [bool; 3]>;

#[derive(Clone, Copy)]
pub enum ButtonSource {
    Mouse,
    Remote,
    Controllers,
}

impl ButtonSource {
    /// Send only the first press and the last release, even across devices.
    pub fn changed(self, held: &mut MouseButtons, button: u8, down: bool) -> bool {
        let was_down = held.contains_key(&button);
        if !down && !was_down {
            return false;
        }
        let sources = held.entry(button).or_default();
        sources[self as usize] = down;
        let is_down = sources.contains(&true);
        if !is_down {
            held.remove(&button);
        }
        was_down != is_down
    }
}

/// Lets go of what the mouse holds; the buttons nobody else holds, whose release the PC needs.
pub fn release_mouse(held: &mut MouseButtons) -> Vec<u8> {
    let buttons: Vec<u8> = held.keys().copied().collect();
    buttons
        .into_iter()
        .filter(|b| ButtonSource::Mouse.changed(held, *b, false))
        .collect()
}

/// `nav_buttons`: the side buttons go to the PC as Back and Forward.
pub fn mouse_button_for(sdl_button: u8, nav_buttons: bool) -> Option<u8> {
    Some(match sdl_button {
        1 => mouse_button::LEFT,
        2 => mouse_button::MIDDLE,
        3 => mouse_button::RIGHT,
        4 if nav_buttons => mouse_button::X1,
        5 if nav_buttons => mouse_button::X2,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_for_button_honors_swap_face_buttons() {
        assert_eq!(nav_for_button(pad::A, false), Some(Nav::Ok));
        assert_eq!(nav_for_button(pad::B, false), Some(Nav::Back));
        assert_eq!(nav_for_button(pad::A, true), Some(Nav::Back));
        assert_eq!(nav_for_button(pad::B, true), Some(Nav::Ok));
        assert_eq!(nav_for_button(pad::BACK, true), Some(Nav::Back));
        assert_eq!(nav_for_button(pad::Y, true), Some(Nav::Menu));
    }

    #[test]
    fn mouse_speed_scales_a_move_and_keeps_what_is_left_over() {
        let mut usual = MouseSpeed::default();
        assert_eq!(usual.scale(3, -7), (3, -7));

        let mut half = MouseSpeed::new(50);
        let moved: i32 = (0..10).map(|_| i32::from(half.scale(1, -1).0)).sum();
        assert_eq!(moved, 5, "ten single steps move half as far, not nowhere");
        assert_eq!(MouseSpeed::new(50).scale(-3, 4), (-1, 2));

        assert_eq!(MouseSpeed::new(200).scale(5, -5), (10, -10));
        assert_eq!(
            MouseSpeed::new(400).scale(30_000, -30_000),
            (i16::MAX, i16::MIN)
        );
        assert_eq!(MouseSpeed::new(0).scale(4, 0), (1, 0), "25% at least");
    }

    #[test]
    fn the_side_buttons_reach_the_pc_only_when_wanted() {
        assert_eq!(mouse_button_for(4, true), Some(mouse_button::X1));
        assert_eq!(mouse_button_for(5, true), Some(mouse_button::X2));
        assert_eq!(mouse_button_for(4, false), None);
        assert_eq!(mouse_button_for(5, false), None);
        assert_eq!(mouse_button_for(1, false), Some(mouse_button::LEFT));
    }

    #[test]
    fn triggers_step_once_per_pull_with_hysteresis() {
        let mut triggers = Triggers::default();
        assert_eq!(triggers.pull(true, 4_000), None);
        assert_eq!(triggers.pull(true, 20_000), Some(true));
        assert_eq!(triggers.pull(true, 32_767), None);
        assert_eq!(triggers.pull(true, 10_000), None);
        assert_eq!(triggers.pull(true, 25_000), None);
        assert_eq!(triggers.pull(false, 22_000), Some(false));
        assert_eq!(triggers.pull(true, 0), None);
        assert_eq!(triggers.pull(true, 22_000), Some(true));

        // Primed held trigger must be released first.
        triggers.prime([true, false]);
        assert_eq!(triggers.pull(false, 25_000), None);
        assert_eq!(triggers.pull(false, 0), None);
        assert_eq!(triggers.pull(false, 25_000), Some(false));
    }

    fn key(scancode: i32, modifiers: u16) -> Key {
        Key {
            scancode,
            keycode: 0,
            modifiers,
            repeat: false,
        }
    }

    #[test]
    fn the_remote_is_in_the_hand_until_a_key_only_a_keyboard_has() {
        let remote = InputSource::Remote;
        let keyboard = InputSource::Keyboard;
        // Arrows, OK, Back and the digits are on both.
        for shared in [82, 81, 80, 79, 40, SCANCODE_WEBOS_BACK, SCANCODE_AC_BACK, 30, 39] {
            assert_eq!(key_device(&key(shared, 0), remote), remote, "{shared}");
            assert_eq!(key_device(&key(shared, 0), keyboard), keyboard, "{shared}");
        }
        // f, Tab, F2 and Ctrl.
        for typed in [9, 43, 59, 224] {
            assert_eq!(key_device(&key(typed, 0), remote), keyboard, "{typed}");
        }
        for coloured in [SCANCODE_WEBOS_RED, SCANCODE_WEBOS_BLUE, SCANCODE_WEBOS_EXIT] {
            assert_eq!(key_device(&key(coloured, 0), keyboard), remote, "{coloured}");
        }
    }

    #[test]
    fn a_short_ok_chooses_and_a_held_one_opens_the_options_once() {
        let start = Instant::now();
        let mut ok = HeldOk::default();
        assert!(!ok.release(), "a release without a press chooses nothing");
        ok.press(start);
        assert!(!ok.due(start + HOLD_OK / 2));
        assert!(ok.release(), "short: it chooses");
        assert!(!ok.due(start + HOLD_OK), "and opens nothing later");

        ok.press(start);
        assert!(ok.due(start + HOLD_OK), "held: the options");
        assert!(!ok.due(start + HOLD_OK * 2), "once");
        assert!(!ok.release(), "letting go chooses nothing in them");

        ok.press(start);
        ok.forget();
        assert!(!ok.due(start + HOLD_OK) && !ok.release());
    }

    #[test]
    fn only_plain_printable_keys_count_as_the_keyboards_text() {
        // a, 1, space and minus type text; Enter, Backspace and Ctrl+C stay keys.
        assert!(types_text(&key(4, 0)));
        assert!(types_text(&key(30, crate::sdl::KMOD_SHIFT)));
        assert!(types_text(&key(44, 0)));
        assert!(types_text(&key(45, 0)));
        assert!(!types_text(&key(40, 0)));
        assert!(!types_text(&key(42, 0)));
        assert!(!types_text(&key(6, crate::sdl::KMOD_CTRL)));
    }

    #[test]
    fn every_key_that_went_down_on_the_pc_comes_up_again() {
        const CTRL: i32 = 224;
        const ALT: i32 = 226;
        const C: i32 = 6;
        const TAB: i32 = 43;
        let all = sdl::KMOD_CTRL | sdl::KMOD_ALT | sdl::KMOD_SHIFT;
        // What the PC still holds after these presses and releases, and how many keys it got:
        // the key, down or up, the modifiers held and whether the TV's keyboard is up.
        let play = |steps: &[(i32, bool, u16, bool)]| {
            let mut held = BTreeSet::new();
            let mut pc = BTreeSet::new();
            let mut sent = 0;
            for &(scancode, down, modifiers, keyboard_up) in steps {
                let does = stream_key(
                    &key(scancode, modifiers),
                    down,
                    keyboard_up,
                    true,
                    &mut held,
                );
                if let StreamKey::Send(vk) = does {
                    let changed = if down { pc.insert(vk) } else { pc.remove(&vk) };
                    assert!(changed, "{steps:?}: {vk:#x} goes {down} twice");
                    sent += 1;
                }
            }
            assert_eq!(pc, held, "{steps:?}");
            (pc.len(), sent)
        };
        for (modifier, flag) in [(CTRL, sdl::KMOD_CTRL), (ALT, sdl::KMOD_ALT)] {
            let first = play(&[
                (modifier, true, flag, true),
                (C, true, flag, true),
                (modifier, false, 0, true),
                (C, false, 0, true),
            ]);
            assert_eq!(first, (0, 4), "the modifier goes up first");
            let last = play(&[
                (modifier, true, flag, true),
                (C, true, flag, true),
                (C, false, flag, true),
                (modifier, false, 0, true),
            ]);
            assert_eq!(last, (0, 4), "the letter goes up first");
        }
        for (held, joins, keyboard_up) in [
            (C, 0, true),
            (SCANCODE_WEBOS_BACK, 0, true),
            (TAB, all, false),
        ] {
            let steps = [(held, true, 0, false), (held, false, joins, keyboard_up)];
            assert_eq!(
                play(&steps),
                (0, 2),
                "{held} is down as the keyboard or chord comes"
            );
        }
        // The keyboard's own text is no key on the PC, also when Ctrl joins before its release.
        assert_eq!(
            play(&[(C, true, 0, true), (C, false, sdl::KMOD_CTRL, true)]),
            (0, 0)
        );
    }

    #[test]
    fn back_exit_and_the_menu_chord_act_once_on_their_press() {
        let mut held = BTreeSet::new();
        let mut does = |key: Key, down, keyboard_up, sends_back| {
            stream_key(&key, down, keyboard_up, sends_back, &mut held)
        };
        let all = sdl::KMOD_CTRL | sdl::KMOD_ALT | sdl::KMOD_SHIFT;
        let (back, exit, chord) = (
            key(SCANCODE_WEBOS_BACK, 0),
            key(SCANCODE_WEBOS_EXIT, 0),
            key(43, all),
        );
        for (key, keyboard_up, first) in [
            (back, true, StreamKey::CloseKeyboard),
            (back, false, StreamKey::OpenMenu),
            (exit, true, StreamKey::OpenMenu),
            (chord, false, StreamKey::OpenMenu),
        ] {
            assert_eq!(does(key, true, keyboard_up, false), first);
            let again = Key {
                repeat: true,
                ..key
            };
            assert_eq!(does(again, true, keyboard_up, false), StreamKey::Nothing);
            assert_eq!(does(key, false, keyboard_up, false), StreamKey::Nothing);
        }
        assert_eq!(does(back, true, true, true), StreamKey::CloseKeyboard);
        assert_eq!(does(back, false, true, true), StreamKey::Nothing);
        assert_eq!(does(back, true, false, true), StreamKey::Send(VK_ESCAPE));
        assert_eq!(does(back, false, false, true), StreamKey::Send(VK_ESCAPE));
    }

    #[test]
    fn releasing_the_remote_does_not_end_a_mouse_drag() {
        use ButtonSource::{Mouse, Remote};
        let mut held = MouseButtons::new();
        let right = mouse_button::RIGHT;
        assert!(Mouse.changed(&mut held, right, true));
        assert!(!Remote.changed(&mut held, right, false));
        assert!(!Remote.changed(&mut held, right, true));
        assert!(!Mouse.changed(&mut held, right, false));
        assert!(Remote.changed(&mut held, right, false));
        assert!(held.is_empty());
    }

    #[test]
    fn the_red_key_is_the_right_mouse_button() {
        let mut held = BTreeSet::new();
        let red = key(SCANCODE_WEBOS_RED, 0);
        let again = Key {
            repeat: true,
            ..red
        };
        let right = StreamKey::Mouse(mouse_button::RIGHT);
        for keyboard_up in [false, true] {
            assert_eq!(stream_key(&red, true, keyboard_up, true, &mut held), right);
            assert_eq!(
                stream_key(&again, true, keyboard_up, true, &mut held),
                StreamKey::Nothing
            );
            assert_eq!(stream_key(&red, false, keyboard_up, true, &mut held), right);
        }
        assert!(held.is_empty());
    }

    #[test]
    fn menu_chord_matches_ctrl_alt_shift_tab_only() {
        let mods = sdl::KMOD_CTRL | sdl::KMOD_ALT | sdl::KMOD_SHIFT;
        assert!(is_menu_chord(&key(43, mods)));
        // Keycode Tab (0x09) with unknown scancode also matches.
        assert!(is_menu_chord(&Key { scancode: 0, keycode: 0x09, modifiers: mods, repeat: false }));
        assert!(!is_menu_chord(&key(43, sdl::KMOD_CTRL | sdl::KMOD_ALT)));
        assert!(!is_menu_chord(&key(43, sdl::KMOD_ALT)));
        assert!(!is_menu_chord(&key(4, mods)));
    }

    #[test]
    fn back_keys_are_distinct_from_raw_escape_and_exit() {
        assert!(is_back_key(&key(SCANCODE_WEBOS_BACK, 0)));
        assert!(is_back_key(&key(SCANCODE_AC_BACK, 0)));
        assert!(!is_back_key(&key(41, 0)));
        assert!(!is_back_key(&key(SCANCODE_WEBOS_EXIT, 0)));
        assert!(is_exit_key(&key(SCANCODE_WEBOS_EXIT, 0)));
        assert_eq!(virtual_key_for(&key(41, 0)), Some(VK_ESCAPE));
        assert_eq!(virtual_key_for(&key(227, 0)), Some(0x5B));
    }
}
