//! Keyboard shortcuts: Nightjar's own keys and controller buttons ([`KEYS`], [`PAD`]), the one
//! list the key handling and the help lists share, and the user's saved key chords that the stream
//! controls send to the PC (`Shortcuts`, in the Android app's file format).

use std::borrow::Cow;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::config::GamepadQuitCombo;
use crate::gamepad_types::{quit_mask, sdl_button_index};
use crate::strings::{en, tr, trf};

use nightjar_policy::http::HostPlatform;
use nightjar_policy::shortcuts::{self as policy, Bound, Client, HotkeyBindings, HotkeyError};
pub use nightjar_policy::shortcuts::{
    HOLD_MS, MAX_BYTES, Shortcut, ShortcutError, Shortcuts, key_code,
};

type LayoutCharHook = fn(u16) -> Option<char>;

/// Optional layout resolver registered by the media/SDL layer (takes a Windows virtual-key code
/// and returns the character printed by that physical key in the active keyboard layout).
static LAYOUT_CHAR_HOOK: OnceLock<LayoutCharHook> = OnceLock::new();

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Per-test-thread layout character resolver override (`use_layout` in runtime/help tests).
    static TEST_LAYOUT_CHAR: std::cell::Cell<Option<LayoutCharHook>> = const { std::cell::Cell::new(None) };
    /// Optional per-test-thread hotkey store isolation (activated by
    /// `isolate_thread_hotkeys_for_test` so parallel tests that rebind hotkeys never clash).
    static THREAD_HOTKEYS: std::cell::RefCell<Option<HotkeyState>> = const { std::cell::RefCell::new(None) };
}

/// Registers the SDL keyboard-layout character resolver used when formatting `Key::Vk` labels.
pub fn register_layout_char_hook(hook: LayoutCharHook) {
    let _ = LAYOUT_CHAR_HOOK.set(hook);
}

/// Overrides the keyboard-layout character resolver on the current thread (used by tests).
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_layout_char_hook(hook: Option<LayoutCharHook>) {
    TEST_LAYOUT_CHAR.with(|cell| cell.set(hook));
}

fn layout_char(code: u16) -> Option<char> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = TEST_LAYOUT_CHAR.with(|cell| cell.get()) {
        return hook(code);
    }
    LAYOUT_CHAR_HOOK.get().and_then(|hook| hook(code))
}

/// Why a shortcut file or chord was refused, in the user's language.
pub fn error_text(error: &ShortcutError) -> String {
    match error {
        ShortcutError::Timing => tr("Use 1–16 steps, hold 10–5000 ms, wait 0–10000 ms, up to 30 s total.").into(),
        ShortcutError::TooLarge => tr("Shortcut file is larger than 64 KiB.").into(),
        ShortcutError::Invalid(detail) => trf("Invalid shortcut file: {}", &[detail]),
        ShortcutError::Version => tr("Unsupported shortcut file version.").into(),
        ShortcutError::TooMany => tr("You can save up to 32 shortcuts.").into(),
        ShortcutError::BadId => tr("Invalid or repeated shortcut ID.").into(),
        ShortcutError::BadName => {
            tr("Use a name between 1 and 80 characters without control characters.").into()
        }
        ShortcutError::ChordTooLong => tr("Use a chord of at most 256 characters.").into(),
        ShortcutError::ChordLength => tr("Use between 1 and 8 keys in each chord.").into(),
        ShortcutError::UnsupportedKey(key) => trf("Unsupported key: {}", &[key]),
        ShortcutError::RepeatedKey(key) => trf("Repeated key: {}", &[key]),
        ShortcutError::Gone => tr("Shortcut no longer exists.").into(),
    }
}

pub fn parse(text: &str) -> Result<Shortcuts, String> {
    Shortcuts::parse(text).map_err(|e| error_text(&e))
}

pub fn read(path: &Path) -> Result<Shortcuts, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut text = String::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    parse(&text)
}

/// Saves a chord typed in the launcher's editor (`CTRL + SHIFT + ESC`) over `id`, or as a new
/// shortcut.
pub fn save(
    shortcuts: &mut Shortcuts,
    id: Option<&str>,
    name: &str,
    chord: &str,
) -> Result<(), String> {
    let step = policy::MacroStep::from_chord(chord, policy::timed::DEFAULT_HOLD_MS, 0)
        .map_err(|e| error_text(&e))?;
    save_steps(shortcuts, id, name, vec![step])
}

pub fn save_steps(
    shortcuts: &mut Shortcuts,
    id: Option<&str>,
    name: &str,
    steps: Vec<policy::MacroStep>,
) -> Result<(), String> {
    // The time in a new one's ID: another window may add one before either sees the other's, and
    // the two would be one in the file.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    shortcuts
        .save_steps(id, name, steps, &format!("desktop-{now:x}"))
        .map(drop)
        .map_err(|e| error_text(&e))
}

/// What one of Nightjar's keys or buttons does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Help,
    Move,
    Select,
    Back,
    Options,
    AddPc,
    Unstar,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Fullscreen,
    OpenSettings,
    PreviousTab,
    NextTab,
    Screenshot,
    StreamControls,
    StreamShortcuts,
    Disconnect,
    Capture,
    MouseMode,
    /// Automatic mouse mode: lock the mode it is in, or go automatic again.
    MouseModeLock,
    Overlay,
    SendClipboard,
    FetchClipboard,
    Minimize,
    PcKeyboard,
    ControllerMouse,
    /// Alt+Tab and the like: to the PC or kept here.
    SystemKeys,
}

impl Action {
    /// What the lists call it, in English (drawn through `tr`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Help => en("Help"),
            Self::Move => en("Move between items"),
            Self::Select => en("Open or select"),
            Self::Back => en("Go back"),
            Self::Options => en("Options for a PC or game"),
            Self::AddPc => en("Add a PC (on the PCs page)"),
            Self::Unstar => en("Remove a favourite"),
            Self::ZoomIn => en("Zoom in"),
            Self::ZoomOut => en("Zoom out"),
            Self::ZoomReset => en("Reset zoom"),
            Self::Fullscreen => en("Full screen"),
            Self::OpenSettings => en("Settings"),
            Self::PreviousTab => en("Previous tab"),
            Self::NextTab => en("Next tab"),
            Self::Screenshot => en("Save a screenshot"),
            Self::StreamControls => en("Control Center"),
            Self::StreamShortcuts => en("Shortcuts & help"),
            Self::Disconnect => en("Leave"),
            Self::Capture => en("Free or capture the mouse"),
            Self::MouseMode => en("Switch mouse mode"),
            Self::MouseModeLock => en("Lock or unlock the mouse mode"),
            Self::Overlay => en("Performance overlay"),
            Self::SendClipboard => en("Send clipboard to PC"),
            Self::FetchClipboard => en("Copy PC clipboard here"),
            Self::Minimize => en("Minimize the window"),
            Self::PcKeyboard => en("PC keyboard"),
            Self::ControllerMouse => en("Controller mouse"),
            Self::SystemKeys => en("System keys here or on the PC"),
        }
    }

    pub fn from_hotkey(id: &str) -> Option<Action> {
        HOTKEY_ACTIONS
            .iter()
            .find(|(hotkey, _)| *hotkey == id)
            .map(|(_, action)| *action)
    }
}

/// The desktop's stream hotkeys by their ID in nightjar-policy's table.
pub const HOTKEY_ACTIONS: [(&str, Action); 13] = [
    ("stream_menu", Action::StreamControls),
    ("help", Action::StreamShortcuts),
    ("quit", Action::Disconnect),
    ("capture", Action::Capture),
    ("mouse_mode", Action::MouseMode),
    ("mouse_mode_lock", Action::MouseModeLock),
    ("overlay", Action::Overlay),
    ("send_clipboard", Action::SendClipboard),
    ("fetch_clipboard", Action::FetchClipboard),
    ("fullscreen", Action::Fullscreen),
    ("minimize", Action::Minimize),
    ("pc_keyboard", Action::PcKeyboard),
    ("system_keys", Action::SystemKeys),
];

/// Where a key or button works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Launcher,
    Stream,
    /// The launcher and a stream alike.
    Anywhere,
}

impl Scope {
    pub fn covers(self, scope: Scope) -> bool {
        self == scope || self == Scope::Anywhere
    }
}

/// The key a chord ends in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    N,
    F,
    F1,
    F2,
    F10,
    F11,
    F12,
    Question,
    Plus,
    Minus,
    Zero,
    Escape,
    Enter,
    Delete,
    Arrows,
    /// Any key a stream hotkey may use, by its Windows virtual-key code (nightjar-policy's names).
    Vk(u16),
}

impl Key {
    /// The name on the key, in English (drawn through `tr`), choosing macOS or Windows/Linux key
    /// names explicitly.
    pub fn cap_for(self, macos: bool) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Key::Tab => "Tab",
            Key::N => "N",
            Key::F => "F",
            Key::F1 => "F1",
            Key::F2 => "F2",
            Key::F10 => "F10",
            Key::F11 => "F11",
            Key::F12 => "F12",
            Key::Question => "?",
            Key::Plus => "+",
            Key::Minus => "−",
            Key::Zero => "0",
            Key::Escape => "Esc",
            Key::Enter => {
                if macos {
                    "Return"
                } else {
                    en("Enter")
                }
            }
            Key::Delete => {
                if macos {
                    "Fwd Del"
                } else {
                    en("Del")
                }
            }
            Key::Arrows => en("Arrow keys"),
            Key::Vk(code) => return Cow::Owned(vk_cap_for(code, macos)),
        })
    }

    /// The name on the key, in English (drawn through `tr`).
    pub fn cap(self) -> Cow<'static, str> {
        self.cap_for(cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )))
    }
}

/// What a stream hotkey's key is called for the chosen platform (`macos` uses `Return`, `Delete`
/// for Backspace, and `Fwd Del` for Delete). It goes by its place on the keyboard, so a key that
/// prints is named as the layout in use has it there: QWERTY's Z is QWERTZ's Y and AZERTY's W. A
/// layout that agrees with QWERTY there keeps the usual name.
pub fn vk_cap_for(code: u16, macos: bool) -> String {
    // Not macOS is Windows or Linux: Linux calls the key Super, Windows Win.
    let platform = if macos {
        HostPlatform::MacOs
    } else if cfg!(target_os = "linux") {
        HostPlatform::Linux
    } else {
        HostPlatform::Windows
    };
    let named = policy::key_label_for_platform(&policy::key_name(code), platform);
    let Some(usual) = qwerty_character(code) else {
        return named;
    };
    match layout_char(code) {
        Some(there) if capital(there) != capital(usual) => capital(there),
        _ => named,
    }
}

/// What the key with this virtual-key code prints on QWERTY; only keys that print have one.
pub fn qwerty_character(code: u16) -> Option<char> {
    Some(match code {
        0x30..=0x39 => char::from(code as u8),
        0x41..=0x5A => char::from(code as u8).to_ascii_lowercase(),
        0xBA => ';',
        0xBB => '=',
        0xBC => ',',
        0xBD => '-',
        0xBE => '.',
        0xBF => '/',
        0xC0 => '`',
        0xDB => '[',
        0xDC => '\\',
        0xDD => ']',
        0xDE => '\'',
        _ => return None,
    })
}

/// As a key's top shows it. ß stays ß: its capital is two letters.
fn capital(character: char) -> String {
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(one), None) => one.to_string(),
        _ => character.to_string(),
    }
}

/// Modifiers held with a key, then the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Platform primary command modifier: `Cmd` on macOS, `Ctrl` elsewhere (used for launcher
    /// shortcuts like Add PC and zoom; stream hotkeys stay literal `Ctrl`).
    pub command: bool,
    pub key: Key,
}

impl Chord {
    pub const fn key(key: Key) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            command: false,
            key,
        }
    }

    pub const fn ctrl(key: Key) -> Self {
        Self {
            ctrl: true,
            ..Self::key(key)
        }
    }

    /// Launcher command shortcut (`Cmd` on macOS, `Ctrl` on Windows/Linux).
    pub const fn command(key: Key) -> Self {
        Self {
            ctrl: true,
            command: true,
            ..Self::key(key)
        }
    }

    pub const fn shift(key: Key) -> Self {
        Self {
            shift: true,
            ..Self::key(key)
        }
    }

    /// Ctrl+Alt+Shift and the key: Nightjar's own chords in a stream, which never reach the PC.
    pub const fn nightjar(key: Key) -> Self {
        Self {
            ctrl: true,
            alt: true,
            shift: true,
            command: false,
            key,
        }
    }

    pub fn is_nightjar(self) -> bool {
        self.ctrl && self.alt && self.shift
    }

    /// Whether the chord types a character into a text field: a printable key without Ctrl or Alt.
    pub fn types(self) -> bool {
        !self.ctrl
            && !self.alt
            && matches!(
                self.key,
                Key::N | Key::F | Key::Question | Key::Plus | Key::Minus | Key::Zero
            )
    }

    /// A stream hotkey's chord in nightjar-policy's saved form (Ctrl, Alt and Shift, then the key).
    pub fn of_keys(keys: &[String]) -> Self {
        let (modifiers, vk) = policy::hotkey_code(keys);
        Self {
            ctrl: modifiers & 0x02 != 0,
            alt: modifiers & 0x04 != 0,
            shift: modifiers & 0x01 != 0,
            command: false,
            key: Key::Vk(vk),
        }
    }

    /// The names on the keys, left to right, in English (drawn through `tr`), using macOS key
    /// labels (`Cmd` for launcher command chords, `Control`, `Option`, `Return`, `Delete`,
    /// `Fwd Del`) when `macos` is true.
    pub fn caps_for(self, macos: bool) -> Vec<Cow<'static, str>> {
        let mut caps = Vec::with_capacity(4);
        if self.ctrl {
            if macos {
                caps.push(Cow::Borrowed(if self.command {
                    "Cmd"
                } else {
                    en("Control")
                }));
            } else {
                caps.push(Cow::Borrowed(en("Ctrl")));
            }
        }
        if self.alt {
            caps.push(Cow::Borrowed(if macos { "Option" } else { "Alt" }));
        }
        if self.shift {
            caps.push(Cow::Borrowed(en("Shift")));
        }
        caps.push(self.key.cap_for(macos));
        caps
    }

    /// The names on the keys, left to right, in English (drawn through `tr`).
    pub fn caps(self) -> Vec<Cow<'static, str>> {
        self.caps_for(cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )))
    }

    /// The Apple Control key has its own printed name. The translation
    /// for the Work access level with the same spelling is a verb.
    pub fn keycap(cap: &str) -> &str {
        match cap {
            "Control" => cap,
            _ => tr(cap),
        }
    }

    /// The chord as text in the language in use: "Ctrl+Alt+Shift+Q" ("Strg+Alt+Umschalt+Q").
    pub fn text(self) -> String {
        self.caps()
            .iter()
            .map(|cap| Self::keycap(cap))
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// One action's keys in one place: any of `chords` does it.
#[derive(Clone, Debug)]
pub struct KeyBinding {
    pub action: Action,
    pub scope: Scope,
    pub chords: Cow<'static, [Chord]>,
}

const fn keys(action: Action, scope: Scope, chords: &'static [Chord]) -> KeyBinding {
    KeyBinding {
        action,
        scope,
        chords: Cow::Borrowed(chords),
    }
}

/// Every key Nightjar answers to itself besides the stream hotkeys ([`keys_in`] adds them), in
/// the order the lists show them.
pub const KEYS: &[KeyBinding] = &[
    keys(
        Action::Help,
        Scope::Launcher,
        &[Chord::key(Key::F1), Chord::key(Key::Question)],
    ),
    keys(
        Action::Move,
        Scope::Launcher,
        &[Chord::key(Key::Arrows), Chord::key(Key::Tab)],
    ),
    keys(Action::Select, Scope::Launcher, &[Chord::key(Key::Enter)]),
    keys(Action::Back, Scope::Launcher, &[Chord::key(Key::Escape)]),
    keys(
        Action::Options,
        Scope::Launcher,
        &[
            Chord::key(Key::F),
            Chord::key(Key::F2),
            Chord::shift(Key::F10),
        ],
    ),
    keys(Action::AddPc, Scope::Launcher, &[Chord::command(Key::N)]),
    keys(Action::Unstar, Scope::Launcher, &[Chord::key(Key::Delete)]),
    keys(
        Action::ZoomIn,
        Scope::Launcher,
        &[Chord::command(Key::Plus)],
    ),
    keys(
        Action::ZoomOut,
        Scope::Launcher,
        &[Chord::command(Key::Minus)],
    ),
    keys(
        Action::ZoomReset,
        Scope::Launcher,
        &[Chord::command(Key::Zero)],
    ),
    keys(Action::Fullscreen, Scope::Launcher, &[Chord::key(Key::F11)]),
    keys(Action::Screenshot, Scope::Launcher, &[Chord::key(Key::F12)]),
];

/// The user's stream hotkeys and precomputed lookup table.
pub struct HotkeyState {
    pub bindings: HotkeyBindings,
    pub bound: Vec<Bound>,
    /// Each chord's modifiers (Shift 1, Ctrl 2, Alt 4) and virtual-key code, and its action: the
    /// bound chords first, then the old ones.
    pub table: Vec<((u8, u16), Action)>,
}

impl HotkeyState {
    fn new(bindings: HotkeyBindings) -> Self {
        let bound = policy::bound(Client::Desktop, &bindings);
        let mut table = Vec::new();
        for b in &bound {
            if let (Some(keys), Some(action)) = (&b.keys, Action::from_hotkey(b.id)) {
                table.push((policy::hotkey_code(keys), action));
            }
        }
        for b in &bound {
            for keys in &b.old {
                let code = policy::hotkey_code(keys);
                if let Some(action) =
                    Action::from_hotkey(b.id).filter(|_| !table.iter().any(|(c, _)| *c == code))
                {
                    table.push((code, action));
                }
            }
        }
        Self {
            bindings,
            bound,
            table,
        }
    }
}

static HOTKEYS: std::sync::LazyLock<std::sync::RwLock<HotkeyState>> =
    std::sync::LazyLock::new(|| std::sync::RwLock::new(HotkeyState::new(HotkeyBindings::new())));

/// Enables isolated per-thread hotkey state on the current test thread.
#[cfg(any(test, feature = "test-support"))]
pub fn isolate_thread_hotkeys_for_test() {
    THREAD_HOTKEYS.with(|cell| {
        *cell.borrow_mut() = Some(HotkeyState::new(HotkeyBindings::new()));
    });
}

/// Returns a snapshot of the active stream hotkey lookup table (`(modifiers, vk) -> Action`).
pub fn hotkey_table() -> Vec<((u8, u16), Action)> {
    read_hotkeys(|state| state.table.clone())
}

pub fn read_hotkeys<R>(f: impl FnOnce(&HotkeyState) -> R) -> R {
    #[cfg(any(test, feature = "test-support"))]
    {
        THREAD_HOTKEYS.with(|cell| {
            if let Some(state) = cell.borrow().as_ref() {
                return f(state);
            }
            f(&HOTKEYS.read().unwrap_or_else(|e| e.into_inner()))
        })
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        f(&HOTKEYS.read().unwrap_or_else(|e| e.into_inner()))
    }
}

fn store_hotkeys(state: HotkeyState) {
    #[cfg(any(test, feature = "test-support"))]
    {
        let mut leftover = Some(state);
        THREAD_HOTKEYS.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(existing) = slot.as_mut() {
                *existing = leftover.take().unwrap();
            }
        });
        if let Some(state) = leftover {
            *HOTKEYS.write().unwrap_or_else(|e| e.into_inner()) = state;
        }
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        *HOTKEYS.write().unwrap_or_else(|e| e.into_inner()) = state;
    }
}

/// The user's changes to the stream hotkeys.
pub fn hotkey_bindings() -> HotkeyBindings {
    read_hotkeys(|state| state.bindings.clone())
}

/// Replaces the user's changes (stream_hotkeys.json's, at start).
pub fn set_hotkeys(bindings: HotkeyBindings) {
    store_hotkeys(HotkeyState::new(bindings));
}

/// Gives hotkey `id` a recorded chord; nothing changes when it is refused, and the refusal says
/// why (another action's chord names that action).
pub fn record_hotkey(id: &str, keys: &[String]) -> Result<(), String> {
    let mut bindings = hotkey_bindings();
    let keys = policy::check_hotkey(Client::Desktop, id, keys, &bindings)
        .map_err(|e| hotkey_error_text(&e))?;
    bindings.insert(id.to_string(), policy::binding_text(Some(&keys)));
    set_hotkeys(bindings);
    Ok(())
}

/// Turns hotkey `id` off; refused for the last keyboard way out of a captured stream.
pub fn turn_off_hotkey(id: &str) -> Result<(), String> {
    let mut bindings = hotkey_bindings();
    policy::check_off(Client::Desktop, id, &bindings).map_err(|e| hotkey_error_text(&e))?;
    bindings.insert(id.to_string(), policy::binding_text(None));
    set_hotkeys(bindings);
    Ok(())
}

/// Gives hotkey `id` its default back; refused, naming the action, while another one has it.
pub fn reset_hotkey(id: &str) -> Result<(), String> {
    let mut bindings = hotkey_bindings();
    policy::check_reset(Client::Desktop, id, &bindings).map_err(|e| hotkey_error_text(&e))?;
    bindings.remove(id);
    set_hotkeys(bindings);
    Ok(())
}

/// The desktop's stream hotkeys with the user's changes, in list order.
pub fn hotkeys() -> Vec<Bound> {
    read_hotkeys(|state| state.bound.clone())
}

/// Why a recorded chord was refused, in the user's language.
pub fn hotkey_error_text(error: &HotkeyError) -> String {
    hotkey_error_text_for(
        error,
        cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )),
    )
}

/// Like [`hotkey_error_text`], choosing macOS or Windows/Linux key names explicitly.
pub fn hotkey_error_text_for(error: &HotkeyError, macos: bool) -> String {
    match error {
        HotkeyError::Taken(id) => {
            let action = Action::from_hotkey(id).map_or(*id, |action| tr(action.label()));
            trf("Already used by {}", &[&action])
        }
        HotkeyError::Length => tr("Use 2 to 4 keys.").into(),
        HotkeyError::Modifier if macos => {
            tr("Use Control, Option or Shift, without Command.").into()
        }
        HotkeyError::Modifier => {
            tr("Use Ctrl, Alt or Shift, without the Windows or Super key.").into()
        }
        HotkeyError::OneKey if macos => tr("Use one key besides Control, Option and Shift.").into(),
        HotkeyError::OneKey => tr("Use one key besides Ctrl, Alt and Shift.").into(),
        HotkeyError::Reserved if macos => tr("macOS keeps this combination.").into(),
        HotkeyError::Reserved => tr("Windows or Linux keeps this combination.").into(),
        HotkeyError::Typing => tr("This combination is for typing.").into(),
        HotkeyError::LastWayOut => tr("Keep a hotkey for Control Center or Leave.").into(),
        HotkeyError::UnsupportedKey(key) => trf("Unsupported key: {}", &[key]),
        HotkeyError::RepeatedKey(key) => trf("Repeated key: {}", &[key]),
        // The page lists only the desktop's own actions; these name a bug, in English.
        HotkeyError::UnknownAction(_) | HotkeyError::NotHere => format!("{error:?}"),
    }
}

/// The stream hotkeys as bindings: each one's chord, then its old ones; none while it is off.
fn hotkey_bindings_of(bound: &[Bound]) -> Vec<KeyBinding> {
    bound
        .iter()
        .filter_map(|b| {
            let action = Action::from_hotkey(b.id)?;
            let chords: Vec<Chord> = b
                .keys
                .iter()
                .chain(&b.old)
                .map(|keys| Chord::of_keys(keys))
                .collect();
            (!chords.is_empty()).then_some(KeyBinding {
                action,
                scope: Scope::Stream,
                chords: Cow::Owned(chords),
            })
        })
        .collect()
}

/// The bindings that work in `scope`, in list order: in a stream, the stream hotkeys after the
/// keys that work anywhere.
pub fn keys_in(scope: Scope) -> Vec<KeyBinding> {
    let mut list: Vec<KeyBinding> = KEYS
        .iter()
        .filter(|b| b.scope.covers(scope))
        .cloned()
        .collect();
    if scope == Scope::Stream {
        read_hotkeys(|state| list.extend(hotkey_bindings_of(&state.bound)));
    }
    list
}

/// The first chord for `action` in `scope`, for a hint beside a menu entry.
pub fn chord_for(scope: Scope, action: Action) -> Option<Chord> {
    if let Some(binding) = KEYS
        .iter()
        .find(|b| b.scope.covers(scope) && b.action == action)
    {
        return binding.chords.first().copied();
    }
    if scope != Scope::Stream {
        return None;
    }
    read_hotkeys(|state| {
        state
            .bound
            .iter()
            .find(|b| Action::from_hotkey(b.id) == Some(action))
            .and_then(|b| b.keys.iter().chain(&b.old).next())
            .map(|keys| Chord::of_keys(keys))
    })
}

/// A controller button by its place, as SDL names them; the names on it follow the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    South,
    East,
    West,
    North,
    Start,
    Back,
    LeftShoulder,
    RightShoulder,
    DPad,
    LeftStick,
}

impl Button {
    /// The button's bit in `1 << SDL_GamepadButton` masks; none for the D-pad and the stick.
    pub fn bit(self) -> u32 {
        let index = match self {
            Button::South => sdl_button_index::SOUTH,
            Button::East => sdl_button_index::EAST,
            Button::West => sdl_button_index::WEST,
            Button::North => sdl_button_index::NORTH,
            Button::Start => sdl_button_index::START,
            Button::Back => sdl_button_index::BACK,
            Button::LeftShoulder => sdl_button_index::LEFT_SHOULDER,
            Button::RightShoulder => sdl_button_index::RIGHT_SHOULDER,
            Button::DPad | Button::LeftStick => return 0,
        };
        1 << index
    }
}

/// How the buttons are pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Any one of them.
    Any(&'static [Button]),
    /// All of them together.
    Together(&'static [Button]),
    /// The button held down for a moment.
    Hold(Button),
    /// The quit combo chosen in the settings (`gamepad_types::quit_mask`).
    QuitCombo,
}

#[derive(Clone, Copy, Debug)]
pub struct PadBinding {
    pub action: Action,
    pub scope: Scope,
    pub press: Press,
}

const fn pad(action: Action, scope: Scope, press: Press) -> PadBinding {
    PadBinding {
        action,
        scope,
        press,
    }
}

/// Every controller button and combo Nightjar answers to itself, in the order the lists show them.
/// A and B trade places with the Nintendo layout setting ([`pad_action`]).
pub const PAD: &[PadBinding] = &[
    pad(
        Action::Move,
        Scope::Launcher,
        Press::Any(&[Button::DPad, Button::LeftStick]),
    ),
    pad(
        Action::Select,
        Scope::Launcher,
        Press::Any(&[Button::South]),
    ),
    pad(
        Action::Back,
        Scope::Launcher,
        Press::Any(&[Button::East, Button::Back]),
    ),
    pad(
        Action::Options,
        Scope::Launcher,
        Press::Any(&[Button::North, Button::West]),
    ),
    pad(
        Action::OpenSettings,
        Scope::Launcher,
        Press::Any(&[Button::Start]),
    ),
    pad(
        Action::PreviousTab,
        Scope::Launcher,
        Press::Any(&[Button::LeftShoulder]),
    ),
    pad(
        Action::NextTab,
        Scope::Launcher,
        Press::Any(&[Button::RightShoulder]),
    ),
    pad(
        Action::StreamControls,
        Scope::Stream,
        Press::Together(&[Button::Start, Button::Back]),
    ),
    pad(Action::Disconnect, Scope::Stream, Press::QuitCombo),
    pad(
        Action::ControllerMouse,
        Scope::Stream,
        Press::Hold(Button::Start),
    ),
];

pub fn pad_in(scope: Scope) -> impl Iterator<Item = &'static PadBinding> {
    PAD.iter().filter(move |b| b.scope.covers(scope))
}

/// What a button does in the launcher; `swap` is the Nintendo layout setting, with which the
/// south button goes back and the east one selects.
pub fn pad_action(button: Button, swap: bool) -> Option<Action> {
    let button = match (swap, button) {
        (true, Button::South) => Button::East,
        (true, Button::East) => Button::South,
        _ => button,
    };
    pad_in(Scope::Launcher)
        .find(|b| matches!(b.press, Press::Any(buttons) if buttons.contains(&button)))
        .map(|b| b.action)
}

/// The buttons that open the stream controls together, as a `1 << SDL_GamepadButton` mask.
pub fn stream_controls_mask() -> u32 {
    pad_in(Scope::Stream)
        .find_map(|b| match (b.action, b.press) {
            (Action::StreamControls, Press::Together(buttons)) => {
                Some(buttons.iter().map(|b| b.bit()).fold(0, |a, b| a | b))
            }
            _ => None,
        })
        .unwrap_or(0)
}

/// The buttons of a quit combo, in the order the lists name them.
pub fn quit_buttons(combo: GamepadQuitCombo) -> Vec<Button> {
    let mask = quit_mask(combo);
    [
        Button::Start,
        Button::Back,
        Button::LeftShoulder,
        Button::RightShoulder,
        Button::South,
        Button::East,
        Button::West,
        Button::North,
    ]
    .into_iter()
    .filter(|b| mask & b.bit() != 0)
    .collect()
}

// ---------------------------------------------------------------------------
// Workstation Mode shortcut routing & always-usable local input release
// (`docs/designs/32-workstation-mode.md`, §3)
// ---------------------------------------------------------------------------

/// Default modifiers (`Shift | Ctrl | Alt`) for the local Workstation input-release shortcut.
pub const WORK_RELEASE_DEFAULT_MODIFIERS: u8 = 0x07;
/// Default virtual-key code (`VK_R`) for the local Workstation input-release shortcut (`Ctrl+Alt+Shift+R`).
pub const WORK_RELEASE_DEFAULT_VK: u16 = 0x52;
/// Portable saved key names for the default Workstation local input-release shortcut.
pub const WORK_RELEASE_DEFAULT_KEYS: [&str; 4] = ["CTRL", "ALT", "SHIFT", "R"];

/// The default always-usable local input-release chord (`Ctrl+Alt+Shift+R`).
pub const fn default_work_release_chord() -> Chord {
    Chord::nightjar(Key::Vk(WORK_RELEASE_DEFAULT_VK))
}

fn default_work_release_keys() -> Vec<String> {
    WORK_RELEASE_DEFAULT_KEYS
        .iter()
        .map(|k| (*k).to_owned())
        .collect()
}

fn default_true() -> bool {
    true
}

/// How system and window-manager shortcuts are routed during a Nightjar Desktop Workstation
/// session (`docs/designs/32-workstation-mode.md`, §3).
///
/// Regardless of mode or capture state, the local input-release shortcut (default
/// `Ctrl+Alt+Shift+R`) and Nightjar's escape hotkeys always stay local and can never be
/// swallowed by remote capture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkShortcutMode {
    /// Forward OS/window-manager shortcuts (`Alt+Tab`, `Alt+F4`, `Win/Super`, `Ctrl+Shift+Esc`)
    /// to the remote workstation while input is captured; keep the local release shortcut local.
    Workstation,
    /// Keep OS/window-manager shortcuts on the local client even when captured; forward normal
    /// typing and application chords (`Ctrl+C`, `Ctrl+S`, etc.) to the workstation.
    Local,
    /// Forward workstation-local window/task shortcuts (`Alt+F4`, `Ctrl+Shift+Esc`, `Alt+Space`)
    /// when captured and focused, while keeping local OS task/desktop switchers (`Alt+Tab`,
    /// `Alt+Esc`, `Win/Super`, `Ctrl+Esc`) on the local client.
    #[default]
    Smart,
}

impl WorkShortcutMode {
    pub const ALL: [Self; 3] = [Self::Smart, Self::Workstation, Self::Local];

    /// Stable serialized key for settings, telemetry, and UI lookup.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Workstation => "workstation",
            Self::Local => "local",
            Self::Smart => "smart",
        }
    }
}

/// Destination chosen for a keyboard event in a Workstation session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKeyRoute {
    /// Always handled locally to release captured input and surface the toolbar.
    ReleaseInput,
    /// Handled locally by Nightjar itself (Control Center, Disconnect, Overlay, etc.).
    NightjarHotkey(Action),
    /// Kept on the local operating system / window manager.
    LocalOs,
    /// Forwarded to the remote Workstation session.
    RemoteWorkstation,
}

/// Persisted Workstation shortcut routing policy and always-usable local input-release chord.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkShortcutPolicy {
    pub mode: WorkShortcutMode,
    /// Saved key names for the local input-release shortcut. Invalid or empty values fall back
    /// to [`WORK_RELEASE_DEFAULT_KEYS`] (`Ctrl+Alt+Shift+R`) so input release is never lost.
    #[serde(default = "default_work_release_keys")]
    pub release_keys: Vec<String>,
    /// Also treat Nightjar's stream capture toggle (`Action::Capture`, default `Ctrl+Alt+Shift+Z`)
    /// as a local input-release trigger in Workstation sessions.
    #[serde(default = "default_true")]
    pub accept_capture_hotkey_as_release: bool,
}

impl Default for WorkShortcutPolicy {
    fn default() -> Self {
        Self {
            mode: WorkShortcutMode::Smart,
            release_keys: default_work_release_keys(),
            accept_capture_hotkey_as_release: true,
        }
    }
}

impl WorkShortcutPolicy {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates and saves a custom local input-release chord.
    ///
    /// Rejects empty chords, `"off"`, typing chords, OS-reserved chords, and `Win/Super` chords
    /// so the local release shortcut always remains usable and cannot be disabled.
    pub fn set_release_keys(&mut self, keys: &[String]) -> Result<(), HotkeyError> {
        if keys.is_empty()
            || keys
                .iter()
                .any(|k| k.trim().eq_ignore_ascii_case(policy::OFF))
        {
            return Err(HotkeyError::LastWayOut);
        }
        let normalized = policy::hotkey_keys(keys)?;
        self.release_keys = normalized;
        Ok(())
    }

    /// Resets the local input-release shortcut back to `Ctrl+Alt+Shift+R`.
    pub fn reset_release_keys(&mut self) {
        self.release_keys = default_work_release_keys();
    }

    /// Effective `(modifiers, vk)` for the local input-release shortcut. Falls back to
    /// `Ctrl+Alt+Shift+R` (`(0x07, 0x52)`) if persisted keys are empty or invalid.
    pub fn effective_release_code(&self) -> (u8, u16) {
        if let Ok(normalized) = policy::hotkey_keys(&self.release_keys) {
            let code = policy::hotkey_code(&normalized);
            if code.0 != 0 && code.1 != 0 {
                return code;
            }
        }
        (WORK_RELEASE_DEFAULT_MODIFIERS, WORK_RELEASE_DEFAULT_VK)
    }

    /// Effective local input-release [`Chord`] for toolbar hints and help text.
    pub fn release_chord(&self) -> Chord {
        let (modifiers, vk) = self.effective_release_code();
        Chord {
            ctrl: modifiers & 0x02 != 0,
            alt: modifiers & 0x04 != 0,
            shift: modifiers & 0x01 != 0,
            command: false,
            key: Key::Vk(vk),
        }
    }

    /// Returns whether `(modifiers, vk)` matches the always-usable local input-release shortcut.
    /// `modifiers` uses input-packet bits (`Shift 1, Ctrl 2, Alt 4, Win/Super 8`).
    pub fn is_release_chord(&self, modifiers: u8, vk: u16) -> bool {
        (modifiers & 0x0F, vk) == self.effective_release_code()
    }

    /// Decides where a keyboard event `(modifiers, vk)` is routed in a Workstation session.
    ///
    /// Guarantees:
    /// * The local release shortcut ALWAYS resolves to [`WorkKeyRoute::ReleaseInput`] across
    ///   every [`WorkShortcutMode`], whether input is captured or released and whether the
    ///   surface is focused or not — remote capture can never swallow it.
    /// * Nightjar's own stream hotkeys stay local (`Action::Capture` resolves to
    ///   [`WorkKeyRoute::ReleaseInput`] when `accept_capture_hotkey_as_release` is true).
    /// * `Ctrl+Alt+Del` always stays [`WorkKeyRoute::LocalOs`].
    pub fn route_work_key(
        &self,
        modifiers: u8,
        vk: u16,
        input_captured: bool,
        surface_focused: bool,
        nightjar_hotkeys: &[((u8, u16), Action)],
    ) -> WorkKeyRoute {
        let mods = modifiers & 0x0F;

        // 1. Unbypassable local input-release shortcut.
        if self.is_release_chord(mods, vk) {
            return WorkKeyRoute::ReleaseInput;
        }

        // 2. Nightjar's own stream hotkeys stay local and can never be swallowed by capture.
        if let Some((_, action)) = nightjar_hotkeys
            .iter()
            .find(|(code, _)| *code == (mods, vk))
        {
            if *action == Action::Capture && self.accept_capture_hotkey_as_release {
                return WorkKeyRoute::ReleaseInput;
            }
            return WorkKeyRoute::NightjarHotkey(*action);
        }

        // 3. Never forward keys to the remote workstation if the workstation surface lacks focus.
        if !surface_focused {
            return WorkKeyRoute::LocalOs;
        }

        // 4. Kernel Secure Attention Sequence always stays local.
        if is_ctrl_alt_del(mods, vk) {
            return WorkKeyRoute::LocalOs;
        }

        // 5. Route OS / window-manager shortcuts according to mode & capture state.
        let is_local_switcher = is_os_task_or_desktop_switcher(mods, vk);
        let is_window_mgmt = is_window_management_shortcut(mods, vk);
        if is_local_switcher || is_window_mgmt {
            if !input_captured {
                return WorkKeyRoute::LocalOs;
            }
            return match self.mode {
                WorkShortcutMode::Workstation => WorkKeyRoute::RemoteWorkstation,
                WorkShortcutMode::Local => WorkKeyRoute::LocalOs,
                WorkShortcutMode::Smart => {
                    if is_local_switcher {
                        WorkKeyRoute::LocalOs
                    } else {
                        WorkKeyRoute::RemoteWorkstation
                    }
                }
            };
        }

        WorkKeyRoute::RemoteWorkstation
    }
}

const fn is_ctrl_alt_del(mods: u8, vk: u16) -> bool {
    let ctrl = mods & 0x02 != 0;
    let alt = mods & 0x04 != 0;
    ctrl && alt && vk == 0x2E
}

/// OS-level task/desktop switchers (`Win/Super` key or chords, `Alt+Tab`, `Alt+Esc`, `Ctrl+Esc`).
const fn is_os_task_or_desktop_switcher(mods: u8, vk: u16) -> bool {
    let ctrl = mods & 0x02 != 0;
    let alt = mods & 0x04 != 0;
    let win = mods & 0x08 != 0;
    if win || matches!(vk, 0x5B | 0x5C) {
        return true;
    }
    match vk {
        // Alt+Tab, Alt+Shift+Tab, Ctrl+Alt+Tab
        0x09 => alt,
        // Alt+Esc, Alt+Shift+Esc, Ctrl+Esc (without Shift, which is Task Manager)
        0x1B => (alt && !ctrl) || (ctrl && !alt && (mods & 0x01 == 0)),
        _ => false,
    }
}

/// Window- and session-management shortcuts (`Alt+F4`, `Alt+Space`, `Ctrl+Shift+Esc`).
const fn is_window_management_shortcut(mods: u8, vk: u16) -> bool {
    let shift = mods & 0x01 != 0;
    let ctrl = mods & 0x02 != 0;
    let alt = mods & 0x04 != 0;
    match vk {
        // Alt+F4
        0x73 => alt && !ctrl && !shift,
        // Alt+Space (window system menu)
        0x20 => alt && !ctrl && !shift,
        // Ctrl+Shift+Esc (Task Manager inside the workstation)
        0x1B => ctrl && shift && !alt,
        _ => false,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod workstation_tests {
    use super::*;

    const SHIFT: u8 = 0x01;
    const CTRL: u8 = 0x02;
    const ALT: u8 = 0x04;
    const WIN: u8 = 0x08;
    const CAS: u8 = CTRL | ALT | SHIFT;

    const VK_TAB: u16 = 0x09;
    const VK_ESC: u16 = 0x1B;
    const VK_SPACE: u16 = 0x20;
    const VK_DELETE: u16 = 0x2E;
    const VK_C: u16 = 0x43;
    const VK_D: u16 = 0x44;
    const VK_E: u16 = 0x45;
    const VK_R: u16 = 0x52;
    const VK_Z: u16 = 0x5A;
    const VK_LWIN: u16 = 0x5B;
    const VK_F4: u16 = 0x73;

    #[test]
    fn default_release_shortcut_is_ctrl_alt_shift_r_and_never_swallowed_in_any_mode() {
        let policy = WorkShortcutPolicy::default();
        assert_eq!(policy.mode, WorkShortcutMode::Smart);
        assert_eq!(policy.effective_release_code(), (CAS, VK_R));
        assert_eq!(policy.release_chord(), default_work_release_chord());
        assert_eq!(
            policy.release_chord().caps_for(false),
            ["Ctrl", "Alt", "Shift", "R"]
        );
        assert_eq!(
            policy.release_chord().caps_for(true),
            ["Control", "Option", "Shift", "R"]
        );

        let table = hotkey_table();
        for mode in WorkShortcutMode::ALL {
            let mut p = WorkShortcutPolicy {
                mode,
                ..Default::default()
            };
            for captured in [false, true] {
                for focused in [false, true] {
                    assert_eq!(
                        p.route_work_key(CAS, VK_R, captured, focused, &table),
                        WorkKeyRoute::ReleaseInput,
                        "release chord must never be swallowed ({mode:?}, captured={captured}, focused={focused})"
                    );
                }
            }
            // Even with an empty Nightjar hotkey table, release chord still works.
            p.accept_capture_hotkey_as_release = false;
            assert_eq!(
                p.route_work_key(CAS, VK_R, true, true, &[]),
                WorkKeyRoute::ReleaseInput
            );
        }
    }

    #[test]
    fn routing_modes_distinguish_workstation_smart_and_local_shortcuts() {
        let table = hotkey_table();

        // Workstation mode while captured: OS & window shortcuts go remote; Ctrl+Alt+Del stays local.
        let ws = WorkShortcutPolicy {
            mode: WorkShortcutMode::Workstation,
            ..Default::default()
        };
        assert_eq!(
            ws.route_work_key(ALT, VK_TAB, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            ws.route_work_key(WIN, VK_D, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            ws.route_work_key(0, VK_LWIN, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            ws.route_work_key(ALT, VK_F4, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            ws.route_work_key(CTRL | SHIFT, VK_ESC, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            ws.route_work_key(CTRL | ALT, VK_DELETE, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        // When not captured, system shortcuts return to local OS while app chords still follow focus.
        assert_eq!(
            ws.route_work_key(ALT, VK_TAB, false, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            ws.route_work_key(CTRL, VK_C, false, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );

        // Smart mode while captured: window/task-manager shortcuts go remote; local OS switchers stay local.
        let smart = WorkShortcutPolicy {
            mode: WorkShortcutMode::Smart,
            ..Default::default()
        };
        assert_eq!(
            smart.route_work_key(ALT, VK_F4, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            smart.route_work_key(ALT, VK_SPACE, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            smart.route_work_key(CTRL | SHIFT, VK_ESC, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
        assert_eq!(
            smart.route_work_key(ALT, VK_TAB, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            smart.route_work_key(WIN, VK_D, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            smart.route_work_key(CTRL, VK_ESC, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            smart.route_work_key(CTRL, VK_C, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );

        // Local mode while captured: all OS/window shortcuts stay local; app chords go remote.
        let local = WorkShortcutPolicy {
            mode: WorkShortcutMode::Local,
            ..Default::default()
        };
        assert_eq!(
            local.route_work_key(ALT, VK_TAB, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            local.route_work_key(WIN, VK_D, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            local.route_work_key(ALT, VK_F4, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            local.route_work_key(CTRL | SHIFT, VK_ESC, true, true, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            local.route_work_key(CTRL, VK_C, true, true, &table),
            WorkKeyRoute::RemoteWorkstation
        );
    }

    #[test]
    fn unfocused_surface_never_forwards_keys_while_nightjar_hotkeys_stay_local() {
        let table = hotkey_table();
        let ws = WorkShortcutPolicy {
            mode: WorkShortcutMode::Workstation,
            ..Default::default()
        };
        assert_eq!(
            ws.route_work_key(CTRL, VK_C, true, false, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            ws.route_work_key(ALT, VK_TAB, true, false, &table),
            WorkKeyRoute::LocalOs
        );
        assert_eq!(
            ws.route_work_key(CAS, VK_R, true, false, &table),
            WorkKeyRoute::ReleaseInput
        );
        // Nightjar's default Capture hotkey (Ctrl+Alt+Shift+Z) also maps to ReleaseInput when enabled.
        assert_eq!(
            ws.route_work_key(CAS, VK_Z, true, true, &table),
            WorkKeyRoute::ReleaseInput
        );
        // Disconnect (Ctrl+Alt+Shift+Q) stays a local Nightjar hotkey even when captured.
        assert_eq!(
            ws.route_work_key(CAS, 0x51, true, true, &table),
            WorkKeyRoute::NightjarHotkey(Action::Disconnect)
        );
    }

    #[test]
    fn custom_release_shortcut_cannot_be_disabled_and_corrupt_config_falls_back_to_default() {
        let mut policy = WorkShortcutPolicy::default();
        assert!(policy.set_release_keys(&[]).is_err());
        assert!(policy.set_release_keys(&["off".into()]).is_err());
        assert!(
            policy
                .set_release_keys(&["ALT".into(), "TAB".into()])
                .is_err()
        );
        assert!(
            policy
                .set_release_keys(&["WIN".into(), "R".into()])
                .is_err()
        );
        assert!(
            policy
                .set_release_keys(&["CTRL".into(), "C".into()])
                .is_err()
        );

        policy
            .set_release_keys(&["CTRL".into(), "ALT".into(), "SHIFT".into(), "E".into()])
            .unwrap();
        assert_eq!(policy.effective_release_code(), (CAS, VK_E));
        assert_eq!(
            policy.route_work_key(CAS, VK_E, true, true, &[]),
            WorkKeyRoute::ReleaseInput
        );
        policy.reset_release_keys();
        assert_eq!(policy.effective_release_code(), (CAS, VK_R));

        // Corrupt / hand-edited JSON with empty or invalid release_keys falls back to Ctrl+Alt+Shift+R.
        let corrupt: WorkShortcutPolicy =
            serde_json::from_str(r#"{"mode":"workstation","release_keys":[]}"#).unwrap();
        assert_eq!(corrupt.mode, WorkShortcutMode::Workstation);
        assert_eq!(corrupt.effective_release_code(), (CAS, VK_R));
        assert_eq!(
            corrupt.route_work_key(CAS, VK_R, true, true, &[]),
            WorkKeyRoute::ReleaseInput
        );
    }

    #[test]
    fn work_shortcut_policy_json_round_trip() {
        let policy = WorkShortcutPolicy {
            mode: WorkShortcutMode::Workstation,
            release_keys: vec!["CTRL".into(), "ALT".into(), "SHIFT".into(), "E".into()],
            accept_capture_hotkey_as_release: false,
        };
        let encoded = serde_json::to_string(&policy).unwrap();
        let decoded: WorkShortcutPolicy = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, policy);
    }
}
