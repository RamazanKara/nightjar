//! "Send system keys" on Windows: while the stream has the keyboard, a low-level keyboard hook on
//! a thread of its own takes the keys from Windows, the shell's shortcuts (Alt+Tab, Alt+Shift+Tab,
//! the Windows key and Win+key, Alt+Esc, Ctrl+Esc) included, and puts them in SDL's queue itself,
//! where the input filter sends them to the PC at once.
//!
//! nightjar#71: 4.4.0 kept only the shell's keys from Windows and read the others through SDL's
//! raw keyboard input, but with a raw keyboard registered in the process the hook never saw a
//! press, so Alt+Tab still switched away (in a test window as well: Alt+Tab, Ctrl+Alt+Shift+Tab
//! and Alt+Esc all left it, and none did without the raw keyboard). Raw input does not report a
//! key a hook kept either, so the raw keyboard stays off and the hook hands over every key it
//! keeps. SDL's grab installs the same kind of hook, but on the main thread, which answers it only
//! between its waits in the present; Windows passes on a key whose hook answers late and may
//! remove the hook without a word. This thread does nothing but answer the hook, so no key waits
//! for a refresh either. Ctrl+Alt+Del is never a hook's.
//!
//! The lock keys and media keys stay Windows' and come through the window on the main thread,
//! so one pressed a moment before a kept key can reach the PC after it (Caps Lock, then a letter
//! within a frame). Keeping them would leave Windows' lock state and lights behind.
//!
//! A main loop that stopped beating ([`alive`]) for [`ALIVE_MS`] gets no keys kept: a frozen
//! fullscreen stream lets Alt+Tab, the Windows key and Ctrl+Shift+Esc reach Windows, as SDL's
//! hook on the hung thread did.
//!
//! Windows opens its task switcher at Ctrl+Alt+Shift+Tab before the window hears of it, and takes
//! that chord for itself as it does Alt+Tab: RegisterHotKey refuses it (ERROR_HOTKEY_ALREADY_REGISTERED).
//! So a stream hotkey on it that can act now needs a hook without the grab too, with the stream
//! menu open, input released or "Send system keys" off: the hook keeps that one Tab ([`tab_guard`],
//! [`ShellKeyHook::guard`]). A stream that never grabbed has the hook only while the guard is on,
//! so its window in front, and any key but Tab goes straight on ([`passes_by`]).
//!
//! On macOS ([`macos`]) the keyboard grab sends the Mac's own shortcuts too: the menu bar's
//! Command+Q, Command+W, Command+H and Command+M, and WindowServer's Command+Tab, Command+Space,
//! Mission Control, Spaces and screenshot keys, with the same rule for a main loop that stopped
//! beating ([`mac_global_shortcuts`]). A mouse button the player set to Mission Control,
//! Application windows or Show Desktop in macOS is no key and stays with the Mac
//! ([`mac_mouse_action`]).

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};

use sdl3_sys::everything::{SDL_Keymod, SDL_Scancode};

/// The keys the hook takes while grabbed, by virtual key: all but the lock keys (Caps, Num and
/// Scroll Lock), whose state and lights stay Windows' and which SDL reads from the window as
/// before, and VK_PACKET, a touch keyboard's characters.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn kept_key(vk: u32) -> bool {
    !matches!(vk, 0x14 | 0x90 | 0x91 | 0xE7)
}

/// SDL's scancode for a key's scan code and extended flag, as SDL reads a window's key messages
/// (scancodes_windows.h), plus Alt+Print Screen (0x54); None for a key it has none for: a media
/// key, which Windows keeps and SDL hands over, or an added one ([`route`]).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn sdl_scancode(scan: u32, extended: bool) -> Option<SDL_Scancode> {
    use sdl3_sys::everything::*;
    if scan == 0 || scan > 0xFF {
        return None;
    }
    let s = scan & 0x7F;
    let code = if extended {
        match s {
            0x1C => SDL_SCANCODE_KP_ENTER,
            0x1D => SDL_SCANCODE_RCTRL,
            0x35 => SDL_SCANCODE_KP_DIVIDE,
            0x36 => SDL_SCANCODE_RSHIFT,
            0x37 => SDL_SCANCODE_PRINTSCREEN,
            0x38 => SDL_SCANCODE_RALT,
            0x45 => SDL_SCANCODE_NUMLOCKCLEAR,
            0x46 => SDL_SCANCODE_PAUSE,
            0x47 => SDL_SCANCODE_HOME,
            0x48 => SDL_SCANCODE_UP,
            0x49 => SDL_SCANCODE_PAGEUP,
            0x4B => SDL_SCANCODE_LEFT,
            0x4D => SDL_SCANCODE_RIGHT,
            0x4F => SDL_SCANCODE_END,
            0x50 => SDL_SCANCODE_DOWN,
            0x51 => SDL_SCANCODE_PAGEDOWN,
            0x52 => SDL_SCANCODE_INSERT,
            0x53 => SDL_SCANCODE_DELETE,
            0x5B => SDL_SCANCODE_LGUI,
            0x5C => SDL_SCANCODE_RGUI,
            0x5D => SDL_SCANCODE_APPLICATION,
            // Media and browser keys: Windows acts on them, SDL hands them over.
            _ => return None,
        }
    } else {
        match s {
            0x01 => SDL_SCANCODE_ESCAPE,
            0x02..=0x0B => SDL_Scancode(SDL_SCANCODE_1.0 + (s - 0x02) as i32),
            0x0C => SDL_SCANCODE_MINUS,
            0x0D => SDL_SCANCODE_EQUALS,
            0x0E => SDL_SCANCODE_BACKSPACE,
            0x0F => SDL_SCANCODE_TAB,
            0x10 => SDL_SCANCODE_Q,
            0x11 => SDL_SCANCODE_W,
            0x12 => SDL_SCANCODE_E,
            0x13 => SDL_SCANCODE_R,
            0x14 => SDL_SCANCODE_T,
            0x15 => SDL_SCANCODE_Y,
            0x16 => SDL_SCANCODE_U,
            0x17 => SDL_SCANCODE_I,
            0x18 => SDL_SCANCODE_O,
            0x19 => SDL_SCANCODE_P,
            0x1A => SDL_SCANCODE_LEFTBRACKET,
            0x1B => SDL_SCANCODE_RIGHTBRACKET,
            0x1C => SDL_SCANCODE_RETURN,
            0x1D => SDL_SCANCODE_LCTRL,
            0x1E => SDL_SCANCODE_A,
            0x1F => SDL_SCANCODE_S,
            0x20 => SDL_SCANCODE_D,
            0x21 => SDL_SCANCODE_F,
            0x22 => SDL_SCANCODE_G,
            0x23 => SDL_SCANCODE_H,
            0x24 => SDL_SCANCODE_J,
            0x25 => SDL_SCANCODE_K,
            0x26 => SDL_SCANCODE_L,
            0x27 => SDL_SCANCODE_SEMICOLON,
            0x28 => SDL_SCANCODE_APOSTROPHE,
            0x29 => SDL_SCANCODE_GRAVE,
            0x2A => SDL_SCANCODE_LSHIFT,
            0x2B => SDL_SCANCODE_BACKSLASH,
            0x2C => SDL_SCANCODE_Z,
            0x2D => SDL_SCANCODE_X,
            0x2E => SDL_SCANCODE_C,
            0x2F => SDL_SCANCODE_V,
            0x30 => SDL_SCANCODE_B,
            0x31 => SDL_SCANCODE_N,
            0x32 => SDL_SCANCODE_M,
            0x33 => SDL_SCANCODE_COMMA,
            0x34 => SDL_SCANCODE_PERIOD,
            0x35 => SDL_SCANCODE_SLASH,
            0x36 => SDL_SCANCODE_RSHIFT,
            0x37 => SDL_SCANCODE_KP_MULTIPLY,
            0x38 => SDL_SCANCODE_LALT,
            0x39 => SDL_SCANCODE_SPACE,
            0x3A => SDL_SCANCODE_CAPSLOCK,
            0x3B..=0x44 => SDL_Scancode(SDL_SCANCODE_F1.0 + (s - 0x3B) as i32),
            // Pause comes as 0x45 without the extended flag (Num Lock has it).
            0x45 => SDL_SCANCODE_PAUSE,
            0x46 => SDL_SCANCODE_SCROLLLOCK,
            0x47 => SDL_SCANCODE_KP_7,
            0x48 => SDL_SCANCODE_KP_8,
            0x49 => SDL_SCANCODE_KP_9,
            0x4A => SDL_SCANCODE_KP_MINUS,
            0x4B => SDL_SCANCODE_KP_4,
            0x4C => SDL_SCANCODE_KP_5,
            0x4D => SDL_SCANCODE_KP_6,
            0x4E => SDL_SCANCODE_KP_PLUS,
            0x4F => SDL_SCANCODE_KP_1,
            0x50 => SDL_SCANCODE_KP_2,
            0x51 => SDL_SCANCODE_KP_3,
            0x52 => SDL_SCANCODE_KP_0,
            0x53 => SDL_SCANCODE_KP_PERIOD,
            // Print Screen with Alt held (SysRq): Windows' screenshot shortcut.
            0x54 => SDL_SCANCODE_PRINTSCREEN,
            0x56 => SDL_SCANCODE_NONUSBACKSLASH,
            0x57 => SDL_SCANCODE_F11,
            0x58 => SDL_SCANCODE_F12,
            0x59 => SDL_SCANCODE_KP_EQUALS,
            0x5C => SDL_SCANCODE_INTERNATIONAL6,
            0x64..=0x6E => SDL_Scancode(SDL_SCANCODE_F13.0 + (s - 0x64) as i32),
            0x70 => SDL_SCANCODE_INTERNATIONAL2,
            0x71 => SDL_SCANCODE_LANG2,
            0x72 => SDL_SCANCODE_LANG1,
            0x73 => SDL_SCANCODE_INTERNATIONAL1,
            0x76 => SDL_SCANCODE_F24,
            0x77 => SDL_SCANCODE_LANG4,
            0x78 => SDL_SCANCODE_LANG3,
            0x79 => SDL_SCANCODE_INTERNATIONAL4,
            0x7B => SDL_SCANCODE_INTERNATIONAL5,
            0x7D => SDL_SCANCODE_INTERNATIONAL3,
            0x7E => SDL_SCANCODE_KP_COMMA,
            _ => return None,
        }
    };
    Some(code)
}

/// The modifiers held for a key the hook hands over: SDL never sees the ones it keeps, so they
/// come from `kept` (by virtual key), and `windows` adds the ones SDL got from the window (the
/// lock keys, a modifier held from before the grab).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn modifiers(kept: impl Fn(u32) -> bool, windows: SDL_Keymod) -> SDL_Keymod {
    use sdl3_sys::everything::*;
    let held = [
        (0xA0, SDL_KMOD_LSHIFT),
        (0xA1, SDL_KMOD_RSHIFT),
        (0xA2, SDL_KMOD_LCTRL),
        (0xA3, SDL_KMOD_RCTRL),
        (0xA4, SDL_KMOD_LALT),
        (0xA5, SDL_KMOD_RALT),
        (0x5B, SDL_KMOD_LGUI),
        (0x5C, SDL_KMOD_RGUI),
    ];
    SDL_Keymod(
        held.iter()
            .filter(|(vk, _)| kept(*vk))
            .fold(windows.0, |mods, (_, flag)| mods | flag.0),
    )
}

/// A key as the hook last left it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Key {
    Up = 0,
    /// Windows holds it: its press reached Windows, or it was down when the hook started.
    Passed = 1,
    /// Its press was kept from Windows.
    Kept = 2,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Key {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Key::Passed,
            2 => Key::Kept,
            _ => Key::Up,
        }
    }
}

/// One key event through the hook: whether it is kept from Windows (and handed to SDL), and the
/// key's state after, for a key SDL has a scancode for. `grab`: the keyboard is the stream's, its
/// window is in front and the main loop beats. A key goes one way from its press to its release,
/// auto-repeats included: one Windows already holds (Win of the Win+number that brought the
/// stream to the front) stays Windows' until released, or Windows would keep it down; one kept
/// stays kept after the grab ends, so Windows never sees half of it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn step(grab: bool, vk: u32, down: bool, key: Key) -> (bool, Key) {
    match (down, key) {
        (true, Key::Up) if grab && kept_key(vk) => (true, Key::Kept),
        (true, Key::Kept) => (true, Key::Kept),
        (true, _) => (false, Key::Passed),
        (false, Key::Kept) => (true, Key::Up),
        (false, _) => (false, Key::Up),
    }
}

/// Corrects a key's state at a press before [`step`]. `held`: Windows already holds it (a low-
/// level hook runs before Windows applies the event), so a press the table missed, between the
/// seed and the hook going in, is a repeat of Windows' and not a new one to keep. `idle_ms`: since
/// the key's last event; a kept key whose release the hook never saw (Ctrl+Alt+Del took it to the
/// secure desktop) is pressed afresh once the grab is off and it has been quiet a while.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn settle(grab: bool, key: Key, held: bool, idle_ms: u64) -> Key {
    let key = if key == Key::Kept && !grab && idle_ms > REPEAT_MS {
        Key::Up
    } else {
        key
    };
    if key == Key::Up && held {
        Key::Passed
    } else {
        key
    }
}

/// Whether a kept key's event is an auto-repeat: a press while it is kept and the last key
/// pressed (Windows repeats only that one), within [`REPEAT_MS`] of its last event. A release the
/// hook never saw (Ctrl+Alt+Del, Win+L: the secure desktop took it) leaves the key kept, and the
/// next press is a new one, or the stream would drop it as a repeat (the first Ctrl+C after).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn repeats(key: Key, down: bool, idle_ms: u64, last_pressed: bool) -> bool {
    down && key == Key::Kept && last_pressed && idle_ms <= REPEAT_MS
}

/// Longer than any first auto-repeat takes: Windows' longest delay is a second, a PS/2
/// keyboard's own timing is 20 % off either way, and the hook's clock ticks in 15.6 ms steps.
#[cfg_attr(not(windows), allow(dead_code))]
pub const REPEAT_MS: u64 = 2000;

const _: () = assert!(REPEAT_MS > 1000 * 6 / 5 + 16);

/// The scan code of the left Ctrl Windows adds to AltGr.
#[cfg_attr(not(windows), allow(dead_code))]
pub const ALTGR_CTRL: u32 = 0x21D;

/// What the hook does with one key event.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Routed {
    /// Kept from Windows.
    pub swallow: bool,
    /// The state of the event's slot after it; None leaves the slot and its time as they were.
    pub next: Option<Key>,
    /// The key for SDL's queue: its scancode and whether it repeats.
    pub hand_over: Option<(SDL_Scancode, bool)>,
}

/// Routes one key event: `key` is the state of its slot (its virtual key's, or AltGr's added
/// Ctrl's own), `idle_ms` the time since that slot's last event, `held` whether Windows holds the
/// virtual key, `last_pressed` whether it was the last key pressed.
///
/// An event without an SDL scancode is no key of its own but one Windows or the keyboard adds,
/// and never changes its virtual key's state, which belongs to the real key, so a real Ctrl or
/// Shift held around it stays down for the PC. The Shifts a laptop keyboard wraps around the
/// arrows (extended 0x2A) are kept while the real Shift is. AltGr's Ctrl has a slot of its own and
/// goes as its press went, never to SDL: kept while grabbed, as SDL's grab drops it (Windows would
/// hold a Ctrl the stream had: AltGr+Shift+Z as Nightjar's Ctrl+Alt+Shift+Z), and its release
/// reaches Windows when its press did.
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn route(
    grab: bool,
    vk: u32,
    scan: u32,
    extended: bool,
    down: bool,
    key: Key,
    held: bool,
    idle_ms: u64,
    last_pressed: bool,
) -> Routed {
    if scan == ALTGR_CTRL {
        let key = if down {
            settle(grab, key, false, idle_ms)
        } else {
            key
        };
        let (swallow, next) = step(grab, vk, down, key);
        return Routed {
            swallow,
            next: Some(next),
            hand_over: None,
        };
    }
    let Some(scancode) = sdl_scancode(scan, extended) else {
        return Routed {
            swallow: key == Key::Kept,
            next: None,
            hand_over: None,
        };
    };
    let key = if down {
        settle(grab, key, held, idle_ms)
    } else {
        key
    };
    let (swallow, next) = step(grab, vk, down, key);
    Routed {
        swallow,
        next: Some(next),
        hand_over: swallow.then(|| (scancode, repeats(key, down, idle_ms, last_pressed))),
    }
}

/// How long the main loop may go without a beat before the hook lets every key through: above
/// its longest wait (500 ms with no picture due) plus a slow frame.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub const ALIVE_MS: u64 = 1000;

/// Whether the main loop's last beat at `beat_ms` is recent at `now_ms`.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn beating(now_ms: u64, beat_ms: u64) -> bool {
    now_ms.saturating_sub(beat_ms) < ALIVE_MS
}

/// The modifiers of the one Tab chord a hotkey can have that Windows takes ahead of the window:
/// nightjar_policy refuses Alt+Tab, Alt+Shift+Tab and Ctrl+Alt+Tab, and Windows leaves Ctrl+Tab and
/// Ctrl+Shift+Tab to the window.
#[cfg_attr(not(windows), allow(dead_code))]
fn tab_chord_mods() -> SDL_Keymod {
    use sdl3_sys::everything::*;
    SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0 | SDL_KMOD_LSHIFT.0)
}

/// The stream hotkey on that chord, if any.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tab_chord_action() -> Option<crate::shortcuts::Action> {
    use crate::shortcuts::Scope;
    use crate::shortcuts_runtime::key_action;
    key_action(
        Scope::Stream,
        sdl3_sys::everything::SDL_SCANCODE_TAB,
        tab_chord_mods(),
    )
}

/// Whether the hook keeps the chord's Tab without the grab: its window has the keyboard and `action`,
/// the hotkey on the chord, does something now. With the stream menu open only its own chords act
/// (`menu_step`, the rest go to its widgets), and Microphone only leaves the chord to Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tab_guard(
    action: Option<crate::shortcuts::Action>,
    focused: bool,
    grab: bool,
    menu_visible: bool,
    mic_only: bool,
) -> bool {
    use crate::shortcuts::Action;
    focused
        && !grab
        && !mic_only
        && action.is_some_and(|action| {
            !menu_visible || matches!(action, Action::StreamControls | Action::StreamShortcuts)
        })
}

/// Whether exactly the chord's modifiers are held (`held`, by left and right virtual key). `altgr`:
/// AltGr's added Ctrl is down, so a left Ctrl in Windows' state is no Ctrl of the user's.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tab_chord_held(held: impl Fn(u32) -> bool, altgr: bool) -> bool {
    (held(0xA0) || held(0xA1))
        && ((held(0xA2) && !altgr) || held(0xA3))
        && (held(0xA4) || held(0xA5))
        && !held(0x5B)
        && !held(0x5C)
}

/// Whether the chord counts a modifier as held: Windows holds it, or the grab kept it, as with the
/// modifiers still down from the chord that opened the menu. A kept one quiet for longer than
/// [`settle`] allows does not count: its release may be lost (Ctrl+Alt+Del leaves Ctrl and Alt kept,
/// and Shift+Tab is not the chord).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tab_chord_modifier(windows: bool, key: Key, idle_ms: u64) -> bool {
    windows || (key == Key::Kept && idle_ms <= REPEAT_MS)
}

/// Whether an event goes straight on, with no look at the foreground or Windows' key state: nothing
/// is grabbed and nothing kept of this key. Tab may be the chord's, and AltGr's added Ctrl has to
/// remember how its press went, as a press Windows held then repeats into a grab.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn passes_by(grabbed: bool, vk: u32, altgr: bool, key: Key) -> bool {
    !grabbed && vk != TAB && !altgr && key == Key::Up
}

/// What a change of the guard does to the hook: on, a new one, as Windows may have removed the last
/// without a word; off, none in a stream that never grabbed (the grab's hook stays to the end, so a
/// kept key is released where it was pressed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum GuardStep {
    Reinstall,
    Remove,
    Keep,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn guard_step(on: bool, ever_grabbed: bool) -> GuardStep {
    match (on, ever_grabbed) {
        (true, _) => GuardStep::Reinstall,
        (false, false) => GuardStep::Remove,
        (false, true) => GuardStep::Keep,
    }
}

/// Whether the hook can go now that nothing guards the chord. Not with its Tab kept: a hotkey that
/// took the focus leaves the chord held, and the Tab's next repeat would reach Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn unhooks_now(tab: Key) -> bool {
    tab != Key::Kept
}

/// Whether the keyboard is grabbed: input is captured (keys go to the PC, the stream menu is
/// closed, the window is the PC's input) and "Send system keys" is on. Windowed or fullscreen,
/// relative or desktop pointer alike; out of focus, the hook and SDL let the keys be.
pub fn keyboard_grab(captured: bool, system_keys: bool) -> bool {
    captured && system_keys
}

/// "Send system keys" as it holds now: with "System keys only in full screen", only while the
/// stream's window is full screen. In a window those keys then stay with this computer, as
/// they do with Send system keys off.
pub fn sent(system_keys: bool, fullscreen_only: bool, fullscreen: bool) -> bool {
    system_keys && (!fullscreen_only || fullscreen)
}

/// [`sent`] unless the stream's hotkey or Control Center row has said otherwise (`toggled`): that
/// choice then holds through clicks, focus and full screen changes until the stream ends.
pub fn sent_now(
    toggled: Option<bool>,
    system_keys: bool,
    fullscreen_only: bool,
    fullscreen: bool,
) -> bool {
    toggled.unwrap_or_else(|| sent(system_keys, fullscreen_only, fullscreen))
}

/// The toggle of a stream that reconnects on its own, for the stream that takes over from it:
/// `(host id, app id, toggled)`.
static CARRIED: std::sync::Mutex<Option<(u64, i32, bool)>> = std::sync::Mutex::new(None);

pub fn carry(host: u64, app: i32, toggled: Option<bool>) {
    *CARRIED.lock().unwrap_or_else(|p| p.into_inner()) = toggled.map(|to_pc| (host, app, to_pc));
}

/// What a stream starts with: nothing unless it is an automatic reconnect of the same game. Every
/// start takes the carried choice, so it never reaches another stream.
pub fn take_carried(host: u64, app: i32, reconnect: bool) -> Option<bool> {
    let carried = CARRIED.lock().unwrap_or_else(|p| p.into_inner()).take();
    carried
        .filter(|&(h, a, _)| reconnect && h == host && a == app)
        .map(|(_, _, to_pc)| to_pc)
}

/// The key the PC ignores, sent between an Alt or Win going down and up so it is not taken as a
/// tap (Android's `PcKeyboardEngine.NEUTRAL_VK`).
pub const NEUTRAL_VK: u16 = 0xE8;

/// The last key sent down was Alt or Win, and when (SDL's nanoseconds): what opens the PC's menu
/// bar or Start menu if it goes up next. Any other key going down ends that.
pub fn lone_after_press(code: u16, at: u64) -> Option<(u16, u64)> {
    matches!(code, 0x5B | 0x5C | 0xA4 | 0xA5).then_some((code, at))
}

/// Whether a lone Alt or Win about to go up needs [`NEUTRAL_VK`] first: the system keys are kept
/// here, and either this window no longer has the keyboard (Alt+Tab and the like, done on this
/// computer) or the press came with the focus, still held from switching back.
pub fn masks_release(
    kept_here: bool,
    lone: Option<(u16, u64)>,
    focused: bool,
    gained_at: u64,
) -> bool {
    /// Nanoseconds after the focus in which a press is the one already held.
    const WITH_FOCUS: u64 = 100_000_000;
    kept_here && lone.is_some_and(|(_, at)| !focused || at.saturating_sub(gained_at) < WITH_FOCUS)
}

/// macOS: the change WindowServer's global shortcuts (Command+Tab, Command+Space, Mission Control,
/// the screenshot keys) need, if any. They are off, going to the PC, while the stream holds the
/// keyboard (`wanted`) and its main loop beats; a frozen stream gives them back to the Mac, as the
/// Windows hook lets keys through. `off`: as they are now. Some(off) changes them.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn mac_global_shortcuts(off: bool, wanted: bool, beating: bool) -> Option<bool> {
    let to_pc = wanted && beating;
    (to_pc != off).then_some(to_pc)
}

/// macOS: whether the watcher keeps looking at the beat: the global shortcuts are off, or the
/// stream still holds the keyboard and a stopped loop may beat again.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn mac_global_shortcuts_watched(off: bool, wanted: bool) -> bool {
    off || wanted
}

/// macOS: WindowServer's global shortcuts are enabled (`CGSGlobalHotKeyEnable`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MAC_HOTKEYS_ENABLE: i32 = 0;

/// macOS: WindowServer's global shortcuts are disabled (`CGSGlobalHotKeyDisable`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MAC_HOTKEYS_DISABLE: i32 = 1;

/// macOS: what the state machine wants WindowServer to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum MacGlobalAction {
    /// Read WindowServer's current mode; unless the shortcuts are already off, turn them off to
    /// the PC and take ownership of restoring the mode that was read.
    Disable,
    /// Put WindowServer's global shortcuts back to the saved mode.
    Restore { mode: i32 },
}

/// macOS: the global shortcuts' state for the whole process.
///
/// The rules live here as a pure state machine so every failure path is testable without
/// WindowServer:
/// - `owned_disable`: this process disabled the shortcuts and owns restoring them.
/// - `saved_mode`: the mode read from WindowServer before disabling and restored on release.
/// - `disable_unavailable`: reading or disabling failed, so future disables are skipped. It NEVER
///   suppresses restoring a mode this process owns (`owned_disable`).
/// - `restore_refused`: a restore failed and already logged its warning; retries continue until
///   WindowServer accepts the mode.
/// - `lent`: the Mac has its shortcuts back for its mouse buttons, though the stream still holds
///   the keyboard: one opened Mission Control or the like ([`mac_mouse_action`]), or the pointer
///   left the stream ([`mac_lends_to_pointer`]). Until the stream's window gets input again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct MacGlobalState {
    owned_disable: bool,
    saved_mode: i32,
    disable_unavailable: bool,
    restore_refused: bool,
    lent: bool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl MacGlobalState {
    pub const fn new() -> Self {
        Self {
            owned_disable: false,
            saved_mode: MAC_HOTKEYS_ENABLE,
            disable_unavailable: false,
            restore_refused: false,
            lent: false,
        }
    }

    pub fn owned_disable(&self) -> bool {
        self.owned_disable
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn saved_mode(&self) -> i32 {
        self.saved_mode
    }

    pub fn disable_unavailable(&self) -> bool {
        self.disable_unavailable
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn restore_refused(&self) -> bool {
        self.restore_refused
    }

    /// What WindowServer action to take this pass, if any. Pure.
    pub fn next_action(&self, wanted: bool, beating: bool) -> Option<MacGlobalAction> {
        let wanted = wanted && !self.disable_unavailable && !self.lent;
        match mac_global_shortcuts(self.owned_disable, wanted, beating) {
            Some(true) => Some(MacGlobalAction::Disable),
            Some(false) => Some(MacGlobalAction::Restore {
                mode: self.saved_mode,
            }),
            _ => None,
        }
    }

    /// Whether the watcher thread must keep running: owned shortcuts still need restoring, or the
    /// stream holds the keyboard and disabling is still possible (a stopped loop may beat again).
    pub fn needs_watcher(&self, wanted: bool) -> bool {
        mac_global_shortcuts_watched(self.owned_disable, wanted && !self.disable_unavailable)
    }

    /// The Mac gets its shortcuts back for a while: while what a mouse button opened is on
    /// screen, so the same button closes it, or while the pointer is off the stream.
    pub fn lend(&mut self) {
        self.lent = true;
    }

    pub fn lent(&self) -> bool {
        self.lent
    }

    /// The stream's window has input again, or the stream took or released the keyboard since.
    /// Returns whether the shortcuts were lent.
    pub fn end_loan(&mut self) -> bool {
        std::mem::take(&mut self.lent)
    }

    /// The prior mode to save and disable from, given WindowServer's current mode (`None` when
    /// the getter is unavailable or failed): `None` when the prior mode is unknown or already
    /// disabled, so this stream never overwrites an unknown or externally-disabled mode.
    pub fn disable_prior(current_mode: Option<i32>) -> Option<i32> {
        match current_mode {
            Some(MAC_HOTKEYS_DISABLE) | None => None,
            Some(mode) => Some(mode),
        }
    }

    /// `set_mode(MAC_HOTKEYS_DISABLE)` returned 0: take ownership of restoring `prior_mode`.
    pub fn note_disabled(&mut self, prior_mode: i32) {
        self.owned_disable = true;
        self.saved_mode = prior_mode;
        self.restore_refused = false;
    }

    /// Disabling failed (`-1` or a CGError), or a watcher could not start: leave the shortcuts
    /// alone from now on. Never clears `owned_disable`, so a restore still owned is attempted.
    pub fn note_disable_failed(&mut self) {
        self.disable_unavailable = true;
    }

    /// Restoring returned 0: the Mac has its shortcuts back.
    pub fn note_restored(&mut self) {
        self.owned_disable = false;
        self.restore_refused = false;
    }

    /// Restoring failed: keep ownership and retry. Returns true for the first failure so the
    /// warning is logged once while retries continue.
    pub fn note_restore_failed(&mut self) -> bool {
        let first = !self.restore_refused;
        self.restore_refused = true;
        first
    }
}

/// macOS: what System Settings (Desktop & Dock, Shortcuts) lets a mouse button open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum MacMouseAction {
    MissionControl,
    ApplicationWindows,
    ShowDesktop,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl MacMouseAction {
    /// By its number in macOS's table of shortcuts (`AppleSymbolicHotKeys`); the second number of
    /// each is the same shortcut with Shift, in slow motion. None for any other shortcut.
    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            38 | 40 => Some(Self::MissionControl),
            39 | 41 => Some(Self::ApplicationWindows),
            42 | 43 => Some(Self::ShowDesktop),
            _ => None,
        }
    }

    /// What the Dock, which draws all three, is asked with; Apple's Mission Control app sends the
    /// same.
    pub fn dock_notification(self) -> &'static std::ffi::CStr {
        match self {
            Self::MissionControl => c"com.apple.expose.awake",
            Self::ApplicationWindows => c"com.apple.expose.front.awake",
            Self::ShowDesktop => c"com.apple.showdesktop.awake",
        }
    }
}

/// macOS: a mouse button's entry in the table of shortcuts; `nj_mouse_shortcut` in
/// `macos_system_keys.m`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct MacMouseShortcut {
    pub id: i32,
    /// The button as a bit: 1 << `NSEvent.buttonNumber`.
    pub buttons: u32,
    /// `NSEventModifierFlags`.
    pub modifiers: u32,
}

/// Shift, Control, Option and Command in `NSEventModifierFlags`: Caps Lock and the side of a key
/// don't count.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAC_MODIFIERS: u32 = 0x1E_0000;

/// macOS: whether the Mac gets its shortcuts back because the pointer is off the stream
/// (`over_stream`) while the stream still has the keyboard. A click there is another app's:
/// Nightjar never hears of it, so only WindowServer can open Mission Control for it.
///
/// Command+Tab and the like still go to the PC: Control, Option, Command or Fn going down ends
/// it, ahead of the key that follows. So does any modifier no mouse shortcut has.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn mac_lends_to_pointer(
    shortcuts: &[MacMouseShortcut],
    over_stream: bool,
    modifiers: u32,
) -> bool {
    /// Control, Option, Command and Fn: what the keyboard's shortcuts start with.
    const STARTS_A_SHORTCUT: u32 = 0x9C_0000;
    !over_stream
        && modifiers & STARTS_A_SHORTCUT == 0
        && shortcuts
            .iter()
            .any(|s| s.modifiers & MAC_MODIFIERS == modifiers & MAC_MODIFIERS)
}

/// macOS: what the player set this mouse button to open on the Mac, if anything.
/// WindowServer switches its shortcuts off as a whole ([`MacGlobalState`]), these with the
/// keyboard's, so while they are off the press arrives here and would go to the PC as a click.
/// "Send system keys" is about keys: the button does what the Mac says, as with the setting off.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn mac_mouse_action(
    shortcuts: &[MacMouseShortcut],
    button: i32,
    modifiers: u32,
) -> Option<MacMouseAction> {
    let bit = u32::try_from(button)
        .ok()
        .and_then(|button| 1u32.checked_shl(button))?;
    shortcuts
        .iter()
        .filter(|s| s.buttons == bit && s.modifiers & MAC_MODIFIERS == modifiers & MAC_MODIFIERS)
        .find_map(|s| MacMouseAction::from_id(s.id))
}

/// Logs an SDL keyboard-grab result and returns it unchanged, for the grab call sites: a
/// discarded `SDL_SetWindowKeyboardGrab` failure used to pass silently, so "Send system keys"
/// promised Alt+Tab/Super the compositor never handed over (Wayland especially). Callers keep
/// their behaviour; only the log gains the reason.
pub fn log_keyboard_grab_result(grabbed: bool) -> bool {
    if !grabbed {
        eprintln!(
            "nightjar: SDL keyboard grab refused ({}); system shortcuts stay with this desktop",
            crate::sdl::error()
        );
    }
    grabbed
}

#[cfg(windows)]
static GRAB: AtomicBool = AtomicBool::new(false);
/// The hook keeps the chord's Tab without the grab ([`tab_guard`]).
#[cfg(windows)]
static GUARD: AtomicBool = AtomicBool::new(false);
/// The hook goes at the Tab's release ([`unhooks_now`]).
#[cfg(windows)]
static UNHOOK_AT_RELEASE: AtomicBool = AtomicBool::new(false);
/// The stream window's HWND: the hook takes keys only while it is in front.
#[cfg(windows)]
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The stream window's SDL id, for the key events the hook hands over.
#[cfg(windows)]
static WINDOW_ID: AtomicU32 = AtomicU32::new(0);
/// The main loop's last beat, in GetTickCount64 milliseconds.
#[cfg(windows)]
static BEAT: AtomicU64 = AtomicU64::new(0);
/// [`Key`] by virtual key; only the hook's thread writes it.
#[cfg(windows)]
static KEYS: [AtomicU8; 256] = [const { AtomicU8::new(Key::Up as u8) }; 256];
/// Each key's last event, in the hook's event time (milliseconds).
#[cfg(windows)]
static LAST: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
/// AltGr's added Ctrl ([`ALTGR_CTRL`]) as the hook last left it, and its last event's time: a
/// slot of its own beside the real left Ctrl's.
#[cfg(windows)]
static ALTGR_CTRL_KEY: AtomicU8 = AtomicU8::new(Key::Up as u8);
#[cfg(windows)]
static ALTGR_CTRL_LAST: AtomicU32 = AtomicU32::new(0);
/// The virtual key last pressed: Windows repeats only that one.
#[cfg(windows)]
static LAST_PRESSED: AtomicU32 = AtomicU32::new(u32::MAX);
#[cfg_attr(not(windows), allow(dead_code))]
const TAB: u32 = 0x09;
/// The thread message that reinstalls the hook.
#[cfg(windows)]
const REHOOK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP;
/// The thread message that removes it.
#[cfg(windows)]
const UNHOOK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

#[cfg(windows)]
fn now_ms() -> u64 {
    // SAFETY: no arguments.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

/// The main loop beats once per pass: the hook keeps keys only while it does, and macOS's
/// shortcuts go to the PC only while it does.
pub fn alive() {
    #[cfg(windows)]
    BEAT.store(now_ms(), Ordering::Release);
    #[cfg(target_os = "macos")]
    macos::alive();
}

/// Clears stale [`Key::Kept`] entries back to [`Key::Up`] when returning from focus loss or the
/// secure desktop (`Ctrl+Alt+Del`), leaving [`Key::Passed`] and [`Key::Up`] unchanged.
#[cfg(test)]
pub fn reset_kept_keys(keys: &mut [Key; 256]) -> usize {
    let mut cleared = 0;
    for slot in keys.iter_mut() {
        if *slot == Key::Kept {
            *slot = Key::Up;
            cleared += 1;
        }
    }
    cleared
}

/// Resolves a [`Key::Kept`] slot during a non-fresh reseed (`seed(false)`): clears it to
/// [`Key::Up`] when the key is no longer physically pressed so returning from `Ctrl+Alt+Del` /
/// secure desktop within [`REPEAT_MS`] never drops the first `Ctrl`/`Alt` chord.
#[cfg(any(windows, test))]
pub fn clear_kept_on_reseed(key: Key, physically_down: bool) -> Key {
    if key == Key::Kept && !physically_down {
        Key::Up
    } else {
        key
    }
}

/// Sets each key from Windows' state when the hook starts: a key already down is Windows' until
/// its release. `fresh`: a new stream, where no press is kept; a reinstall clears any kept key
/// that is no longer physically pressed (such as after `Ctrl+Alt+Del` / secure desktop).
#[cfg(windows)]
fn seed(fresh: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    if fresh {
        ALTGR_CTRL_KEY.store(Key::Up as u8, Ordering::Relaxed);
        LAST_PRESSED.store(u32::MAX, Ordering::Relaxed);
    } else if Key::from_u8(ALTGR_CTRL_KEY.load(Ordering::Relaxed)) == Key::Kept {
        // SAFETY: any virtual key.
        let lctrl_down = unsafe { GetAsyncKeyState(0xA2) } < 0;
        // SAFETY: any virtual key.
        let ralt_down = unsafe { GetAsyncKeyState(0xA5) } < 0;
        if !lctrl_down && !ralt_down {
            ALTGR_CTRL_KEY.store(Key::Up as u8, Ordering::Relaxed);
        }
    }
    for (vk, key) in KEYS.iter().enumerate() {
        // SAFETY: any virtual key.
        let down = unsafe { GetAsyncKeyState(vk as i32) } < 0;
        let current = Key::from_u8(key.load(Ordering::Relaxed));
        if !fresh && current == Key::Kept {
            let next = clear_kept_on_reseed(current, down);
            if next != current {
                key.store(next as u8, Ordering::Relaxed);
                if LAST_PRESSED.load(Ordering::Relaxed) == vk as u32 {
                    LAST_PRESSED.store(u32::MAX, Ordering::Relaxed);
                }
            }
            continue;
        }
        key.store(
            if down { Key::Passed } else { Key::Up } as u8,
            Ordering::Relaxed,
        );
    }
}

/// Whether a modifier is really down, by its slot: one kept is, Windows knows of one it holds, and
/// AltGr's added Ctrl, which has a slot of its own, is no real Ctrl.
#[cfg(windows)]
fn modifier_down(vk: u32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    match Key::from_u8(KEYS[vk as usize].load(Ordering::Relaxed)) {
        Key::Up => false,
        Key::Kept => true,
        Key::Passed => {
            // SAFETY: any virtual key.
            let state = unsafe { GetAsyncKeyState(vk as i32) };
            state < 0
        }
    }
}

/// Hands a key the hook kept to SDL's queue as the window would have: SDL's filter runs on this
/// thread and sends it to the PC at once, and the main loop gets it marked, as it got the raw
/// keyboard's. `raw`: Windows' scan code, as SDL reports it. `also`: modifiers known held, whose
/// window messages SDL may not have read yet.
#[cfg(windows)]
fn hand_over(scancode: SDL_Scancode, raw: u16, down: bool, repeat: bool, also: SDL_Keymod) {
    use sdl3_sys::everything::*;
    // SAFETY: SDL takes events and reads its modifier state from any thread; a key event's fields.
    let pushed = unsafe {
        // The modifiers Windows holds too: the window's messages for them may still be on their way.
        let mods = modifiers(modifier_down, SDL_Keymod(SDL_GetModState().0 | also.0));
        let mut event: SDL_Event = std::mem::zeroed();
        event.key.r#type = if down {
            SDL_EVENT_KEY_DOWN
        } else {
            SDL_EVENT_KEY_UP
        };
        event.key.windowID = SDL_WindowID(WINDOW_ID.load(Ordering::Acquire));
        // SDL_GLOBAL_KEYBOARD_ID, as SDL sends a window's keys.
        event.key.which = SDL_KeyboardID(0);
        event.key.scancode = scancode;
        // The keycode stays SDLK_UNKNOWN: SDL's keymap is the main thread's (a layout change
        // frees it), and a kept key types no text, so the text field must not wait for its echo
        // (text_field::types is false for it). The PC and Nightjar's shortcuts go by scancode.
        event.key.key = SDLK_UNKNOWN;
        event.key.r#mod = mods;
        event.key.raw = raw;
        event.key.down = down;
        event.key.repeat = repeat;
        SDL_PushEvent(&mut event)
    };
    if !pushed {
        eprintln!(
            "nightjar: a key kept from Windows was lost: {}",
            crate::sdl::error()
        );
    }
}

#[cfg(windows)]
unsafe extern "system" fn hook(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::*;
    if code == HC_ACTION as i32 {
        // SAFETY: Windows passes a KBDLLHOOKSTRUCT with HC_ACTION.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if let Some(key) = KEYS.get(info.vkCode as usize) {
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let (scan, extended) = if info.scanCode != 0 {
                (info.scanCode, info.flags.0 & LLKHF_EXTENDED.0 != 0)
            } else {
                // A key injected by virtual key alone: its scan code, as SDL looks it up.
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
                };
                // SAFETY: a virtual key from Windows.
                match unsafe { MapVirtualKeyW(info.vkCode, MAPVK_VK_TO_VSC_EX) } {
                    0xE11D => (0x45, false),
                    scan => (scan & 0xFF, scan >> 8 == 0xE0),
                }
            };
            let altgr = scan == ALTGR_CTRL;
            let (slot, last) = if altgr {
                (&ALTGR_CTRL_KEY, &ALTGR_CTRL_LAST)
            } else {
                (key, &LAST[info.vkCode as usize])
            };
            let state = Key::from_u8(slot.load(Ordering::Relaxed));
            let grabbed = GRAB.load(Ordering::Acquire);
            if passes_by(grabbed, info.vkCode, altgr, state) {
                if down {
                    LAST_PRESSED.store(info.vkCode, Ordering::Relaxed);
                }
                // SAFETY: the arguments Windows passed.
                return unsafe { CallNextHookEx(None, code, wparam, lparam) };
            }
            let guarded = !grabbed
                && down
                && info.vkCode == TAB
                && GUARD.load(Ordering::Acquire)
                && tab_chord_held(
                    |vk| {
                        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
                        let vk = vk as usize;
                        // SAFETY: any virtual key.
                        let state = unsafe { GetAsyncKeyState(vk as i32) };
                        tab_chord_modifier(
                            state < 0,
                            Key::from_u8(KEYS[vk].load(Ordering::Relaxed)),
                            u64::from(info.time.wrapping_sub(LAST[vk].load(Ordering::Relaxed))),
                        )
                    },
                    Key::from_u8(ALTGR_CTRL_KEY.load(Ordering::Relaxed)) != Key::Up,
                );
            // SAFETY: no arguments.
            let grab = (grabbed || guarded)
                && unsafe { GetForegroundWindow() }.0 as isize == WINDOW.load(Ordering::Acquire)
                && beating(now_ms(), BEAT.load(Ordering::Acquire));
            let idle_ms = u64::from(info.time.wrapping_sub(last.load(Ordering::Relaxed)));
            let held = down && !altgr && {
                use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
                // SAFETY: a virtual key from Windows.
                let state = unsafe { GetAsyncKeyState(info.vkCode as i32) };
                state < 0
            };
            let last_pressed = LAST_PRESSED.load(Ordering::Relaxed) == info.vkCode;
            let routed = route(
                grab,
                info.vkCode,
                scan,
                extended,
                down,
                state,
                held,
                idle_ms,
                last_pressed,
            );
            if let Some(next) = routed.next {
                slot.store(next as u8, Ordering::Relaxed);
                last.store(info.time, Ordering::Relaxed);
                if down && !altgr {
                    LAST_PRESSED.store(info.vkCode, Ordering::Relaxed);
                }
            }
            if let Some((scancode, repeat)) = routed.hand_over {
                let raw = scan as u16 | if extended { 0xE000 } else { 0 };
                hand_over(
                    scancode,
                    raw,
                    down,
                    repeat,
                    if guarded {
                        tab_chord_mods()
                    } else {
                        SDL_Keymod(0)
                    },
                );
            }
            if info.vkCode == TAB
                && routed.next == Some(Key::Up)
                && UNHOOK_AT_RELEASE.swap(false, Ordering::Relaxed)
            {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                // SAFETY: no arguments, then this thread's own queue, which it reads after this event.
                if let Err(error) = unsafe {
                    PostThreadMessageW(
                        windows::Win32::System::Threading::GetCurrentThreadId(),
                        UNHOOK,
                        WPARAM(0),
                        LPARAM(0),
                    )
                } {
                    eprintln!("nightjar: the keyboard hook stays as it was: {error}");
                }
            }
            if routed.swallow {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: the arguments Windows passed.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Installs the hook on the calling thread, which must pump its messages.
#[cfg(windows)]
fn install() -> windows::core::Result<windows::Win32::UI::WindowsAndMessaging::HHOOK> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, WH_KEYBOARD_LL};
    // SAFETY: the hook procedure lives as long as the program.
    unsafe {
        GetModuleHandleW(None).and_then(|module| {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), Some(module.into()), 0)
        })
    }
}

/// The hook's thread, from the first grab or guard to the end of the stream.
#[cfg(windows)]
pub struct ShellKeyHook {
    thread_id: u32,
    ever_grabbed: bool,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl ShellKeyHook {
    /// Starts the thread and installs the hook; the error when Windows refused it.
    pub fn start() -> Result<Self, String> {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
        };
        use windows::Win32::UI::WindowsAndMessaging::*;
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("nightjar-system-keys".into()).spawn(move || {
            // Windows drops a hook that answers late; under load this thread must still run first.
            // SAFETY: this thread's pseudo handle.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
            GRAB.store(false, Ordering::Release);
            GUARD.store(false, Ordering::Release);
            UNHOOK_AT_RELEASE.store(false, Ordering::Relaxed);
            seed(true);
            let mut hook = match install() {
                Ok(hook) => Some(hook),
                Err(error) => {
                    let _ = tx.send(Err(error.to_string()));
                    return;
                }
            };
            // Force Windows to allocate this thread's message queue before
            // sending `thread_id` back so an immediate `PostThreadMessageW`
            // (`REHOOK`/`UNHOOK`/`WM_QUIT`) never hits `ERROR_INVALID_THREAD_ID`.
            let mut message = MSG::default();
            // SAFETY: initializes the current thread's message queue without removing messages.
            let _ = unsafe { PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE) };
            // SAFETY: no arguments.
            let _ = tx.send(Ok(unsafe { GetCurrentThreadId() }));
            // SAFETY: this thread's queue; WM_QUIT (Drop) ends it.
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                if !matches!(message.message, REHOOK | UNHOOK) {
                    continue;
                }
                UNHOOK_AT_RELEASE.store(false, Ordering::Relaxed);
                if message.message == UNHOOK && !unhooks_now(Key::from_u8(KEYS[TAB as usize].load(Ordering::Relaxed))) {
                    UNHOOK_AT_RELEASE.store(true, Ordering::Relaxed);
                    continue;
                }
                // Windows may have removed the hook without a word: a new one each time the grab
                // or the guard turns on.
                if let Some(old) = hook.take() {
                    // SAFETY: the hook this thread installed.
                    let _ = unsafe { UnhookWindowsHookEx(old) };
                }
                if message.message == UNHOOK {
                    continue;
                }
                seed(false);
                match install() {
                    Ok(new) => hook = Some(new),
                    Err(error) => eprintln!("nightjar: system keys and the Ctrl+Alt+Shift+Tab hotkey reach Windows until the next grab or focus: keyboard hook: {error}"),
                }
            }
            if let Some(hook) = hook {
                // SAFETY: the hook this thread installed.
                let _ = unsafe { UnhookWindowsHookEx(hook) };
            }
        }).map_err(|error| error.to_string())?;
        match rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                ever_grabbed: false,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(
                "the keyboard hook thread (nightjar-system-keys) did not start within 10 s".into(),
            ),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err("the hook thread ended".into())
            }
        }
    }

    /// Whether the hook takes the keyboard, from which window (`hwnd`) and for which SDL window
    /// (`window_id`). Turning the grab on reinstalls the hook.
    pub fn set(&mut self, grab: bool, hwnd: isize, window_id: sdl3_sys::everything::SDL_WindowID) {
        Self::window(hwnd, window_id);
        self.ever_grabbed |= grab;
        if grab && !GRAB.swap(grab, Ordering::AcqRel) {
            self.post(REHOOK);
        } else {
            GRAB.store(grab, Ordering::Release);
        }
    }

    /// Whether the hook keeps the chord's Tab without the grab, from which window; call it when
    /// that changes ([`tab_guard`]).
    pub fn guard(&mut self, on: bool, hwnd: isize, window_id: sdl3_sys::everything::SDL_WindowID) {
        Self::window(hwnd, window_id);
        GUARD.store(on, Ordering::Release);
        match guard_step(on, self.ever_grabbed) {
            GuardStep::Reinstall => self.post(REHOOK),
            GuardStep::Remove => self.post(UNHOOK),
            GuardStep::Keep => {}
        }
    }

    fn window(hwnd: isize, window_id: sdl3_sys::everything::SDL_WindowID) {
        alive();
        WINDOW_ID.store(window_id.0, Ordering::Release);
        WINDOW.store(hwnd, Ordering::Release);
    }

    fn try_post(&self, message: u32) -> windows::core::Result<()> {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;
        // SAFETY: the hook thread's id.
        unsafe { PostThreadMessageW(self.thread_id, message, WPARAM(0), LPARAM(0)) }
    }

    fn post(&self, message: u32) {
        if let Err(error) = self.try_post(message) {
            eprintln!("nightjar: the keyboard hook stays as it was: {error}");
        }
    }
}

#[cfg(windows)]
impl Drop for ShellKeyHook {
    fn drop(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::WM_QUIT;
        GRAB.store(false, Ordering::Release);
        GUARD.store(false, Ordering::Release);
        // SAFETY: the hook thread's id; its message queue was created before `start` returned.
        match self.try_post(WM_QUIT) {
            Ok(()) => {
                if let Some(thread) = self.thread.take() {
                    nightjar_core::hang::join_within(
                        thread,
                        "the keyboard hook thread (nightjar-system-keys)",
                        nightjar_core::hang::SLOW_PART,
                        |line| eprintln!("nightjar: {line}"),
                    );
                }
            }
            Err(error) => {
                eprintln!("nightjar: keyboard hook thread did not accept WM_QUIT: {error}");
                if let Some(thread) = self.thread.take()
                    && thread.is_finished()
                {
                    let _ = thread.join();
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod reset_kept_tests {
    use super::*;

    #[test]
    fn reset_kept_and_reseed_clear_stale_kept_keys_after_secure_desktop() {
        const LCTRL: usize = 0xA2;
        const LALT: usize = 0xA4;
        const LWIN: usize = 0x5B;

        // Re-seeding clears Kept entries that are no longer physically down while preserving
        // physically held Kept keys and Passed/Up entries.
        assert_eq!(clear_kept_on_reseed(Key::Kept, false), Key::Up);
        assert_eq!(clear_kept_on_reseed(Key::Kept, true), Key::Kept);
        assert_eq!(clear_kept_on_reseed(Key::Passed, false), Key::Passed);
        assert_eq!(clear_kept_on_reseed(Key::Up, true), Key::Up);

        let mut keys = [Key::Up; 256];
        keys[LCTRL] = Key::Kept;
        keys[LALT] = Key::Kept;
        keys[LWIN] = Key::Passed;

        assert_eq!(reset_kept_keys(&mut keys), 2);
        assert_eq!(keys[LCTRL], Key::Up);
        assert_eq!(keys[LALT], Key::Up);
        assert_eq!(keys[LWIN], Key::Passed);

        // Returning from Ctrl+Alt+Del within REPEAT_MS (e.g. 50 ms) must accept the fresh
        // Ctrl press as a brand-new press, never dropping it as an auto-repeat.
        assert!(!repeats(keys[LCTRL], true, 50, true));
        assert_eq!(
            step(true, LCTRL as u32, true, keys[LCTRL]),
            (true, Key::Kept)
        );
        assert!(!repeats(keys[LALT], true, 50, true));
        assert_eq!(step(true, LALT as u32, true, keys[LALT]), (true, Key::Kept));
    }
}

#[cfg(all(test, windows))]
mod queue_tests {
    use super::*;

    #[test]
    fn thread_queue_created_before_tid_accepts_immediate_post_and_quit() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::*;

        for _ in 0..50 {
            let (tx, rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let mut msg = MSG::default();
                let _ = unsafe { PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE) };
                let _ = tx.send(unsafe { GetCurrentThreadId() });
                let mut saw_rehook = false;
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                    if msg.message == REHOOK {
                        saw_rehook = true;
                    }
                }
                assert!(
                    saw_rehook,
                    "REHOOK posted right after tid arrival must arrive"
                );
            });
            let tid = rx.recv().unwrap();
            unsafe {
                PostThreadMessageW(tid, REHOOK, WPARAM(0), LPARAM(0)).unwrap();
                PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)).unwrap();
            }
            thread.join().unwrap();
        }
    }

    #[test]
    #[ignore = "installs WH_KEYBOARD_LL; run in an interactive desktop session"]
    fn shell_key_hook_start_post_drop_rapid_cycle_never_drops_quit() {
        for _ in 0..20 {
            let hook = ShellKeyHook::start().expect("hook thread starts with ready queue");
            hook.try_post(REHOOK).expect("immediate post finds queue");
            drop(hook);
        }
    }
}
