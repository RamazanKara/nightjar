//! Work input event translator converting SDL3 keyboard scancodes, mouse
//! buttons, native scroll wheel deltas, pen/stylus telemetry, and pointer
//! positions into USB HID usage page 0x07 codes, [`PenSample`]s, and
//! [`WindowController`] queued events.
//!
//! Routes every keyboard event through [`WorkShortcutPolicy`], unconditionally
//! intercepting the local `Ctrl+Alt+Shift+R` [`TranslatedKey::ReleaseInput`]
//! shortcut before any key can be queued or forwarded to the remote host.

pub use nightjar_core::work_input::{
    PEN_BUTTON_BARREL, PEN_BUTTON_ERASER, PEN_BUTTON_MASK, PEN_BUTTON_TIP, PEN_FLAG_IN_RANGE,
    PEN_FLAG_INVERTED, PEN_FLAG_MASK, PEN_MAX_PRESSURE, PEN_MAX_TILT, PenSample,
};
use nightjar_policy::workstation::windows::{
    Error as WindowError, ReleaseReport, WindowController,
};
use sdl3_sys::everything::*;

use std::collections::BTreeSet;

/// Canonical Windows `WHEEL_DELTA` ticks per single SDL3 wheel unit (`1.0` notch = `120`).
pub const WHEEL_TICKS_PER_UNIT: f32 = 120.0;

/// Routing decision made by [`WorkShortcutPolicy`] before any key enters the wire queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkShortcutDecision {
    /// Unconditional local emergency input release (`Ctrl+Alt+Shift+R`). Never forwarded.
    ReleaseInput,
    /// Stays local (media/volume keys, suppressed keys while locally released, or
    /// host-reserved OS chords when system-shortcut forwarding is disabled).
    LocalOnly,
    /// Eligible for USB HID translation and forwarding to the focused Work surface.
    ForwardToWorkstation,
}

/// OS shortcut routing mode for Workstation Mode windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkShortcutMode {
    /// Keep OS chords (`Alt+Tab`, `Win`/`Cmd`, `Win+Tab`, `Ctrl+Alt+Del`) local.
    Local,
    /// Forward all chords (except `Ctrl+Alt+Shift+R` and local volume/mute) to the Workstation.
    #[default]
    Remote,
    /// Forward app chords (e.g. `Win+Arrow`, `Win+E`, `Win+R`) to the Workstation while keeping
    /// OS switcher/security chords (`Alt+Tab`, `Win+Tab`, `Ctrl+Alt+Del`) and bare `Win` taps local.
    Smart,
}

/// Keyboard shortcut routing policy for Workstation Mode windows.
///
/// Guarantees `Ctrl+Alt+Shift+R` ALWAYS resolves to [`WorkShortcutDecision::ReleaseInput`]
/// regardless of any other option or capture state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkShortcutPolicy {
    /// Whether OS system shortcuts (Alt+Tab, Meta/Super) forward when a Work window is focused.
    ///
    /// Setting this to `false` forces [`WorkShortcutMode::Local`] in [`Self::effective_mode`]
    /// for backward compatibility with callers that toggle the boolean field directly.
    pub forward_system_shortcuts: bool,
    /// Fine-grained routing mode used when [`Self::forward_system_shortcuts`] is `true`.
    pub mode: WorkShortcutMode,
}

impl Default for WorkShortcutPolicy {
    fn default() -> Self {
        Self::with_mode(WorkShortcutMode::Remote)
    }
}

impl From<bool> for WorkShortcutPolicy {
    fn from(forward_system_shortcuts: bool) -> Self {
        Self::new(forward_system_shortcuts)
    }
}

impl From<WorkShortcutMode> for WorkShortcutPolicy {
    fn from(mode: WorkShortcutMode) -> Self {
        Self::with_mode(mode)
    }
}

impl WorkShortcutPolicy {
    pub const fn new(forward_system_shortcuts: bool) -> Self {
        Self {
            forward_system_shortcuts,
            mode: if forward_system_shortcuts {
                WorkShortcutMode::Remote
            } else {
                WorkShortcutMode::Local
            },
        }
    }

    pub const fn with_mode(mode: WorkShortcutMode) -> Self {
        Self {
            forward_system_shortcuts: !matches!(mode, WorkShortcutMode::Local),
            mode,
        }
    }

    pub const fn effective_mode(&self) -> WorkShortcutMode {
        if !self.forward_system_shortcuts {
            WorkShortcutMode::Local
        } else {
            self.mode
        }
    }

    pub fn set_mode(&mut self, mode: WorkShortcutMode) {
        self.mode = mode;
        self.forward_system_shortcuts = !matches!(mode, WorkShortcutMode::Local);
    }

    /// Evaluates an SDL3 keyboard event before any HID translation or remote dispatch.
    pub fn evaluate(
        &self,
        scancode: SDL_Scancode,
        modifiers: SDL_Keymod,
        down: bool,
        repeat: bool,
        released_locally: bool,
    ) -> WorkShortcutDecision {
        self.evaluate_with_held(scancode, modifiers, down, repeat, released_locally, false)
    }

    /// Evaluates an SDL3 keyboard event while honoring whether this key is already held on the
    /// remote Workstation. Key-up events for held remote keys are always forwarded so out-of-order
    /// releases or mid-chord policy changes never leave a key stuck down.
    pub fn evaluate_with_held(
        &self,
        scancode: SDL_Scancode,
        modifiers: SDL_Keymod,
        down: bool,
        repeat: bool,
        released_locally: bool,
        key_held_remote: bool,
    ) -> WorkShortcutDecision {
        // Hard safety invariant: Ctrl+Alt+Shift+R ALWAYS releases input locally.
        if down && !repeat && is_release_input_chord(scancode, modifiers) {
            return WorkShortcutDecision::ReleaseInput;
        }
        if released_locally {
            return WorkShortcutDecision::LocalOnly;
        }
        // Never drop a key-up for a key already forwarded to the remote Workstation.
        if !down && key_held_remote {
            return WorkShortcutDecision::ForwardToWorkstation;
        }
        if matches!(
            scancode,
            SDL_SCANCODE_MUTE | SDL_SCANCODE_VOLUMEUP | SDL_SCANCODE_VOLUMEDOWN
        ) {
            return WorkShortcutDecision::LocalOnly;
        }
        match self.effective_mode() {
            WorkShortcutMode::Remote => WorkShortcutDecision::ForwardToWorkstation,
            WorkShortcutMode::Local => {
                if is_system_shortcut(scancode, modifiers) {
                    WorkShortcutDecision::LocalOnly
                } else {
                    WorkShortcutDecision::ForwardToWorkstation
                }
            }
            WorkShortcutMode::Smart => {
                if is_smart_local_shortcut(scancode, modifiers) {
                    WorkShortcutDecision::LocalOnly
                } else {
                    WorkShortcutDecision::ForwardToWorkstation
                }
            }
        }
    }

    fn intercepts_local_os_shortcut(&self, scancode: SDL_Scancode, modifiers: SDL_Keymod) -> bool {
        match self.effective_mode() {
            WorkShortcutMode::Remote => false,
            WorkShortcutMode::Local => is_system_shortcut(scancode, modifiers),
            WorkShortcutMode::Smart => is_smart_local_shortcut(scancode, modifiers),
        }
    }
}

fn is_bare_gui(scancode: SDL_Scancode) -> bool {
    matches!(scancode, SDL_SCANCODE_LGUI | SDL_SCANCODE_RGUI)
}

fn is_local_os_chord(scancode: SDL_Scancode, modifiers: SDL_Keymod) -> bool {
    let has_ctrl = (modifiers & SDL_KMOD_CTRL) != 0;
    let has_alt = (modifiers & SDL_KMOD_ALT) != 0;
    let has_gui = (modifiers & SDL_KMOD_GUI) != 0;
    (has_alt && scancode == SDL_SCANCODE_TAB)
        || (has_gui && scancode == SDL_SCANCODE_TAB)
        || (has_ctrl && has_alt && scancode == SDL_SCANCODE_DELETE)
}

fn is_smart_local_shortcut(scancode: SDL_Scancode, modifiers: SDL_Keymod) -> bool {
    is_bare_gui(scancode) || is_local_os_chord(scancode, modifiers)
}

fn is_system_shortcut(scancode: SDL_Scancode, modifiers: SDL_Keymod) -> bool {
    let has_gui = (modifiers & SDL_KMOD_GUI) != 0;
    is_bare_gui(scancode) || has_gui || is_local_os_chord(scancode, modifiers)
}

fn is_hid_modifier(code: u16) -> bool {
    (0xE0..=0xE7).contains(&code)
}

/// Shift, Ctrl, Alt or the Windows key.
pub fn is_modifier(scancode: SDL_Scancode) -> bool {
    sdl_scancode_to_hid(scancode).is_some_and(is_hid_modifier)
}

/// Stateful dispatch result from [`WorkInputTranslator::translate_key_stateful`], carrying any
/// held remote modifier releases that must be sent before a local OS shortcut takes over, and
/// any deferred Smart-mode `LGUI`/`RGUI` modifier presses that must precede a remote `Win+<key>`
/// chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkKeyDispatch {
    pub modifier_releases: Vec<u16>,
    pub modifier_presses: Vec<u16>,
    pub key: TranslatedKey,
}

/// Where keys go: over an input to the PC, or into what waits for one.
pub trait KeySink {
    /// Whether this key is down there.
    fn holds(&self, code: u16) -> bool;
    fn queue(&mut self, code: u16, down: bool) -> Result<(), WindowError>;
}

/// Result of translating one local keyboard event for Workstation Mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslatedKey {
    /// Always-usable local input-release chord (`Ctrl+Alt+Shift+R`); never forwarded remotely.
    ReleaseInput,
    /// Valid USB HID usage page 0x07 keycode (`0x04..=0xA4` or `0xE0..=0xE7`).
    HidKey { code: u16, down: bool },
    /// Unmapped or local-only key (e.g. volume/mute/unsupported).
    Ignored,
}

/// Result of translating one SDL3 pen/stylus event for Workstation Mode.
/// Deliberately omits [`std::fmt::Debug`] so stylus coordinates and pressure
/// never leak into logs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TranslatedPen {
    /// Canonical stylus sample ready for `Channels::send_pen`.
    Sample(PenSample),
    /// Stylus left proximity; caller should invoke `Channels::release_pen`
    /// and/or send `out_of_range_sample` if present to leave zero held contact.
    ProximityOut {
        out_of_range_sample: Option<PenSample>,
    },
    /// Ignored event (released locally, unmapped/black-bar point, or secondary pen).
    Ignored,
}

#[derive(Default)]
struct WorkPenState {
    active_id: Option<SDL_PenID>,
    last_pos: Option<(u32, u32)>,
    pressure: u16,
    tilt_x: i8,
    tilt_y: i8,
    buttons: u8,
    inverted: bool,
}

impl WorkPenState {
    fn clear(&mut self) {
        self.active_id = None;
        self.last_pos = None;
        self.pressure = 0;
        self.tilt_x = 0;
        self.tilt_y = 0;
        self.buttons = 0;
        self.inverted = false;
    }

    fn sync_sdl_flags(&mut self, state: SDL_PenInputFlags) {
        let mut buttons = 0u8;
        if (state & SDL_PEN_INPUT_DOWN) != SDL_PenInputFlags(0) {
            buttons |= PEN_BUTTON_TIP;
        }
        if (state & SDL_PEN_INPUT_BUTTON_1) != SDL_PenInputFlags(0) {
            buttons |= PEN_BUTTON_BARREL;
        }
        if (state & SDL_PEN_INPUT_BUTTON_2) != SDL_PenInputFlags(0) {
            buttons |= PEN_BUTTON_ERASER;
        }
        self.buttons = buttons & PEN_BUTTON_MASK;
        self.inverted = (state & SDL_PEN_INPUT_ERASER_TIP) != SDL_PenInputFlags(0);
    }

    fn flags(&self, in_range: bool) -> u8 {
        let mut f = 0u8;
        if in_range {
            f |= PEN_FLAG_IN_RANGE;
        }
        if self.inverted {
            f |= PEN_FLAG_INVERTED;
        }
        f & PEN_FLAG_MASK
    }
}

/// Stateful local input translator for Workstation Mode.
#[derive(Default)]
pub struct WorkInputTranslator {
    /// When true, local input capture has been explicitly released by the user
    /// (`Ctrl+Alt+Shift+R` or toolbar button) and remote input is suppressed until re-engaged.
    released_locally: bool,
    shortcut_policy: WorkShortcutPolicy,
    held_remote_keys: BTreeSet<u16>,
    /// Physically held local `LGUI` (`0xE3`) / `RGUI` (`0xE7`) HID codes tracked independently
    /// of remotely submitted keys so intervening local-only media/volume keys do not drop Win
    /// before a subsequent `Win+<key>` chord.
    held_physical_gui: BTreeSet<u16>,
    /// Deferred `LGUI` (`0xE3`) / `RGUI` (`0xE7`) HID keycode buffered in
    /// [`WorkShortcutMode::Smart`] until either a mapped remote chord key (`Win+E`, `Win+Arrow`)
    /// flushes it or bare release / local OS chord (`Win+Tab`) discards it.
    pending_smart_gui: Option<u16>,
    /// "Swap Command and Option keys": Command is the Workstation's Alt, Option its Windows key.
    swap_macos_modifiers: bool,
    right_alt_as_meta: bool,
    pen: WorkPenState,
}

impl WorkInputTranslator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn shortcut_policy(&self) -> WorkShortcutPolicy {
        self.shortcut_policy
    }

    pub fn shortcut_policy_mut(&mut self) -> &mut WorkShortcutPolicy {
        &mut self.shortcut_policy
    }

    pub fn set_swap_macos_modifiers(&mut self, swap: bool) {
        self.swap_macos_modifiers = swap;
    }

    /// Settings sync on every poll. Keep a held key mapped until its release.
    pub fn set_right_alt_as_meta(&mut self, enabled: bool) {
        if !self.held_remote_keys.contains(&0xE6) && !self.held_physical_gui.contains(&0xE7) {
            self.right_alt_as_meta = enabled;
        }
    }

    /// The key a pressed one stands for, as a game stream sends it. `Ctrl+Alt+Shift+R` is read
    /// off the keys as they are, so the way out of a Work window stays where it was.
    fn meant_key(
        &self,
        scancode: SDL_Scancode,
        modifiers: SDL_Keymod,
        pressed: bool,
    ) -> (SDL_Scancode, SDL_Keymod) {
        let scancode = self.meant_pad_key(scancode, modifiers, pressed);
        if is_release_input_chord(scancode, modifiers) {
            (scancode, modifiers)
        } else if self.swap_macos_modifiers {
            crate::stream::swap_macos_modifier_key(scancode, modifiers)
        } else if self.right_alt_as_meta {
            crate::stream::right_alt_to_meta(scancode, modifiers)
        } else {
            (scancode, modifiers)
        }
    }

    /// Only this device knows its Num Lock, so the PC gets the key that the pad stands for. A key
    /// that is held keeps its meaning, also if Num Lock changes meanwhile. A Mac has no Num Lock
    /// and always means the digits.
    fn meant_pad_key(
        &self,
        scancode: SDL_Scancode,
        modifiers: SDL_Keymod,
        pressed: bool,
    ) -> SDL_Scancode {
        let Some(other) = pad_key_without_num_lock(scancode) else {
            return scancode;
        };
        let held = |key| {
            sdl_scancode_to_hid(key).is_some_and(|code| self.held_remote_keys.contains(&code))
        };
        let without = if pressed {
            !cfg!(target_os = "macos") && (modifiers & SDL_KMOD_NUM) == 0
        } else {
            !held(scancode) && held(other)
        };
        if without { other } else { scancode }
    }

    pub fn is_released_locally(&self) -> bool {
        self.released_locally
    }

    /// True while a stylus is currently tracked in proximity by this translator.
    pub fn has_active_pen(&self) -> bool {
        self.pen.active_id.is_some()
    }

    /// Clears local pen tracking state (called on focus loss, revocation, or teardown).
    pub fn clear_pen(&mut self) {
        self.pen.clear();
    }

    /// Consumes active pen tracking state and returns a terminal out-of-range zero-pressure
    /// lift sample at the last valid coordinates (if any) so focus loss, revocation, or
    /// capability loss never leaves a stylus stuck down.
    pub fn take_pen_lift_sample(&mut self) -> Option<PenSample> {
        let sample = self.pen.last_pos.map(|(x, y)| PenSample {
            x,
            y,
            pressure: 0,
            tilt_x: 0,
            tilt_y: 0,
            buttons: 0,
            flags: self.pen.flags(false),
        });
        self.pen.clear();
        sample
    }

    /// Re-engages remote input forwarding (e.g. after the user clicks back into a Work surface).
    pub fn engage(&mut self) {
        self.released_locally = false;
    }

    /// Immediately releases all locally held/queued inputs on `controller`, resets local pen
    /// and tracked remote key state, and marks input as locally released.
    pub fn release_all_held(&mut self, controller: &mut WindowController) -> ReleaseReport {
        self.released_locally = true;
        self.held_remote_keys.clear();
        self.held_physical_gui.clear();
        self.pending_smart_gui = None;
        self.pen.clear();
        controller.emergency_release()
    }

    /// The PC let go of everything: it ended the input or refused it, or another window gets it.
    /// Shift, Ctrl, Alt and the Windows key are still down here and go down there again with the
    /// next key or click. Any other key has to be pressed again.
    pub fn let_go(&mut self, controller: &mut WindowController) -> ReleaseReport {
        self.held_remote_keys.retain(|&code| is_hid_modifier(code));
        self.pen.clear();
        controller.emergency_release()
    }

    /// Presses the Shift, Ctrl, Alt and Windows keys that are down here but not there. That waits
    /// for the next key or click: an Alt alone opens a menu.
    pub fn press_modifiers(&self, sink: &mut impl KeySink) {
        for &code in &self.held_remote_keys {
            if is_hid_modifier(code) && !sink.holds(code) {
                let _ = sink.queue(code, true);
            }
        }
    }

    /// Returns the HID key codes currently tracked as pressed on the remote Workstation.
    pub fn held_remote_keys(&self) -> &BTreeSet<u16> {
        &self.held_remote_keys
    }

    /// Whether the key that comes up now is one of them.
    pub fn holds(&self, scancode: SDL_Scancode, modifiers: SDL_Keymod) -> bool {
        sdl_scancode_to_hid(self.meant_key(scancode, modifiers, false).0)
            .is_some_and(|code| self.held_remote_keys.contains(&code))
    }

    /// Translates an SDL3 keyboard event through [`WorkShortcutPolicy`] into either
    /// [`TranslatedKey::ReleaseInput`], a canonical USB HID usage code, or
    /// [`TranslatedKey::Ignored`]. Tracks held remote keys so key-up
    /// events are never dropped across out-of-order releases or policy changes, buffers bare
    /// `LGUI`/`RGUI` downs in [`WorkShortcutMode::Smart`] so `Win+E` / `Win+Arrow` chords
    /// never lose their Win modifier, and emits releases for held remote modifiers whenever a
    /// local OS shortcut intercepts.
    pub fn translate_key_stateful(
        &mut self,
        scancode: SDL_Scancode,
        modifiers: SDL_Keymod,
        down: bool,
        repeat: bool,
    ) -> WorkKeyDispatch {
        let (scancode, modifiers) = self.meant_key(scancode, modifiers, down && !repeat);
        let effective_mode = self.shortcut_policy.effective_mode();
        if effective_mode != WorkShortcutMode::Smart {
            self.pending_smart_gui = None;
        }
        let code = sdl_scancode_to_hid(scancode);
        if is_bare_gui(scancode)
            && let Some(gui_code) = code
        {
            if down {
                self.held_physical_gui.insert(gui_code);
            } else {
                self.held_physical_gui.remove(&gui_code);
            }
        }
        let held_remote = code.is_some_and(|c| self.held_remote_keys.contains(&c));
        match self.shortcut_policy.evaluate_with_held(
            scancode,
            modifiers,
            down,
            repeat,
            self.released_locally,
            held_remote,
        ) {
            WorkShortcutDecision::ReleaseInput => {
                self.held_remote_keys.clear();
                self.held_physical_gui.clear();
                self.pending_smart_gui = None;
                WorkKeyDispatch {
                    modifier_releases: Vec::new(),
                    modifier_presses: Vec::new(),
                    key: TranslatedKey::ReleaseInput,
                }
            }
            WorkShortcutDecision::LocalOnly => {
                if effective_mode == WorkShortcutMode::Smart
                    && !self.released_locally
                    && is_bare_gui(scancode)
                {
                    if down {
                        if !repeat && let Some(c) = code {
                            self.pending_smart_gui = Some(c);
                        }
                    } else if self.pending_smart_gui == code {
                        self.pending_smart_gui = self.held_physical_gui.iter().next().copied();
                    }
                    return WorkKeyDispatch {
                        modifier_releases: Vec::new(),
                        modifier_presses: Vec::new(),
                        key: TranslatedKey::Ignored,
                    };
                }
                if self.released_locally {
                    self.pending_smart_gui = None;
                    self.held_physical_gui.clear();
                    return WorkKeyDispatch {
                        modifier_releases: Vec::new(),
                        modifier_presses: Vec::new(),
                        key: TranslatedKey::Ignored,
                    };
                }
                let intercepts_os = down
                    && !repeat
                    && self
                        .shortcut_policy
                        .intercepts_local_os_shortcut(scancode, modifiers);
                let modifier_releases = if intercepts_os {
                    self.pending_smart_gui = None;
                    let to_release: Vec<u16> = self
                        .held_remote_keys
                        .iter()
                        .copied()
                        .filter(|c| is_hid_modifier(*c))
                        .collect();
                    for c in &to_release {
                        self.held_remote_keys.remove(c);
                    }
                    to_release
                } else {
                    Vec::new()
                };
                WorkKeyDispatch {
                    modifier_releases,
                    modifier_presses: Vec::new(),
                    key: TranslatedKey::Ignored,
                }
            }
            // Auto-repeat of a key that was pressed before this window had input, such as the
            // Enter that closed the last one. It must be pressed again to count here.
            WorkShortcutDecision::ForwardToWorkstation if down && repeat && !held_remote => {
                WorkKeyDispatch {
                    modifier_releases: Vec::new(),
                    modifier_presses: Vec::new(),
                    key: TranslatedKey::Ignored,
                }
            }
            WorkShortcutDecision::ForwardToWorkstation => {
                let mut modifier_presses = Vec::new();
                let key = match code {
                    Some(c) => {
                        if down && !is_bare_gui(scancode) {
                            if (modifiers & SDL_KMOD_GUI) != 0 {
                                if let Some(gui_code) = self.pending_smart_gui.take()
                                    && self.held_remote_keys.insert(gui_code)
                                {
                                    modifier_presses.push(gui_code);
                                }
                            } else {
                                // Missed GUI key-up followed by a plain key without GUI modifier:
                                // discard stale buffered GUI state.
                                self.pending_smart_gui = None;
                                self.held_physical_gui.clear();
                            }
                        }
                        if down {
                            self.held_remote_keys.insert(c);
                        } else {
                            self.held_remote_keys.remove(&c);
                        }
                        TranslatedKey::HidKey { code: c, down }
                    }
                    None => TranslatedKey::Ignored,
                };
                WorkKeyDispatch {
                    modifier_releases: Vec::new(),
                    modifier_presses,
                    key,
                }
            }
        }
    }

    /// Bit-exact branchless round-half-away-from-zero for finite `f32` values already clamped within
    /// `i16::MIN..=i16::MAX`, avoiding `roundf` PLT/GOT calls on baseline x86-64.
    #[inline(always)]
    fn round_bounded_i32(x: f32) -> i32 {
        // SAFETY: Every caller clamps finite input strictly within `[-32768.0, 32767.0]`, well inside `i32`.
        let i = unsafe { x.to_int_unchecked::<i32>() };
        let rem = x - i as f32;
        i + i32::from(rem >= 0.5) - i32::from(rem <= -0.5)
    }

    /// Scales an SDL3 `SDL_EVENT_MOUSE_WHEEL` `(dx, dy)` delta into canonical `i16`
    /// `WHEEL_DELTA` ticks (`120` per notch) for `Channels::send_wheel`, honoring
    /// `SDL_MOUSEWHEEL_FLIPPED`. Returns `None` when released locally, non-finite, or zero.
    pub fn translate_wheel_ticks(&self, dx: f32, dy: f32, flipped: bool) -> Option<(i16, i16)> {
        if self.released_locally || !dx.is_finite() || !dy.is_finite() {
            return None;
        }
        let sign = if flipped { -1.0f32 } else { 1.0f32 };
        let scale_axis = |delta: f32| -> i16 {
            let v = delta * sign;
            if v.abs() <= 1e-4 {
                return 0;
            }
            let clamped =
                (v * WHEEL_TICKS_PER_UNIT).clamp(f32::from(i16::MIN), f32::from(i16::MAX));
            let scaled = Self::round_bounded_i32(clamped);
            if scaled == 0 {
                if v > 0.0 { 1 } else { -1 }
            } else {
                scaled as i16
            }
        };
        let tick_x = scale_axis(dx);
        let tick_y = scale_axis(dy);
        if tick_x == 0 && tick_y == 0 {
            None
        } else {
            Some((tick_x, tick_y))
        }
    }

    /// Translates an SDL3 pen/stylus event (`SDL_EVENT_PEN_MOTION`, `DOWN`, `UP`, `AXIS`,
    /// `BUTTON_DOWN`, `BUTTON_UP`, `PROXIMITY_OUT`) into a canonical [`PenSample`] or
    /// [`TranslatedPen::ProximityOut`] for `Channels::send_pen` / `Channels::release_pen`.
    ///
    /// Enforces `PEN_MAX_PRESSURE = 1024`, `PEN_MAX_TILT = 90`, `PEN_BUTTON_*`, and
    /// `PEN_FLAG_*`. Returns [`TranslatedPen::Ignored`] when locally released or outside
    /// the mapped surface content area.
    pub fn translate_sdl_pen(
        &mut self,
        event: &SDL_Event,
        map_point: impl FnOnce(f32, f32) -> Option<(u32, u32)>,
    ) -> TranslatedPen {
        // SAFETY: union fields accessed strictly according to `event.r#type`.
        let kind = SDL_EventType(unsafe { event.r#type });
        if kind == SDL_EVENT_PEN_PROXIMITY_OUT {
            // SAFETY: `pproximity` is valid for `SDL_EVENT_PEN_PROXIMITY_OUT`.
            let which = unsafe { event.pproximity.which };
            if self.pen.active_id.is_some_and(|id| id != which) {
                return TranslatedPen::Ignored;
            }
            let sample = self.pen.last_pos.map(|(x, y)| PenSample {
                x,
                y,
                pressure: 0,
                tilt_x: 0,
                tilt_y: 0,
                buttons: 0,
                flags: self.pen.flags(false),
            });
            self.pen.clear();
            return TranslatedPen::ProximityOut {
                out_of_range_sample: sample,
            };
        }

        if self.released_locally {
            return TranslatedPen::Ignored;
        }

        // SAFETY: each SDL pen event variant matches its union field.
        let (which, pen_state, raw_x, raw_y) = unsafe {
            match kind {
                SDL_EVENT_PEN_MOTION => {
                    let e = event.pmotion;
                    (e.which, e.pen_state, e.x, e.y)
                }
                SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                    let e = event.ptouch;
                    (e.which, e.pen_state, e.x, e.y)
                }
                SDL_EVENT_PEN_AXIS => {
                    let e = event.paxis;
                    (e.which, e.pen_state, e.x, e.y)
                }
                SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                    let e = event.pbutton;
                    (e.which, e.pen_state, e.x, e.y)
                }
                _ => return TranslatedPen::Ignored,
            }
        };

        if self.pen.active_id.is_some_and(|active| active != which) {
            return TranslatedPen::Ignored;
        }
        let mapped = map_point(raw_x, raw_y);
        let is_terminal_lift = matches!(kind, SDL_EVENT_PEN_UP | SDL_EVENT_PEN_BUTTON_UP);
        // Never mutate `active_id`, button latches, or pressure for out-of-bounds events
        // (e.g. letterbox black bars), except terminal lifts for an already-tracked pen.
        let (x, y) = match mapped {
            Some(pos) => pos,
            None => {
                if is_terminal_lift && self.pen.active_id == Some(which) {
                    self.pen.sync_sdl_flags(pen_state);
                    // SAFETY: variant-specific fields guarded by `kind`.
                    unsafe {
                        match kind {
                            SDL_EVENT_PEN_UP => {
                                self.pen.buttons &= !PEN_BUTTON_TIP;
                                self.pen.pressure = 0;
                                if event.ptouch.eraser {
                                    self.pen.inverted = true;
                                }
                            }
                            SDL_EVENT_PEN_BUTTON_UP => match event.pbutton.button {
                                1 => self.pen.buttons &= !PEN_BUTTON_BARREL,
                                2 => self.pen.buttons &= !PEN_BUTTON_ERASER,
                                _ => {}
                            },
                            _ => {}
                        }
                    }
                    if let Some((lx, ly)) = self.pen.last_pos {
                        let pressure = if (self.pen.buttons & PEN_BUTTON_TIP) != 0 {
                            self.pen.pressure.min(PEN_MAX_PRESSURE)
                        } else {
                            0
                        };
                        return TranslatedPen::Sample(PenSample {
                            x: lx,
                            y: ly,
                            pressure,
                            tilt_x: self.pen.tilt_x.clamp(-PEN_MAX_TILT, PEN_MAX_TILT),
                            tilt_y: self.pen.tilt_y.clamp(-PEN_MAX_TILT, PEN_MAX_TILT),
                            buttons: self.pen.buttons & PEN_BUTTON_MASK,
                            flags: self.pen.flags(true),
                        });
                    }
                }
                return TranslatedPen::Ignored;
            }
        };

        if self.pen.active_id.is_none() {
            self.pen.active_id = Some(which);
        }

        self.pen.sync_sdl_flags(pen_state);

        // SAFETY: variant-specific fields guarded by `kind`.
        unsafe {
            match kind {
                SDL_EVENT_PEN_DOWN => {
                    self.pen.buttons |= PEN_BUTTON_TIP;
                    if event.ptouch.eraser {
                        self.pen.inverted = true;
                    }
                    if self.pen.pressure == 0 {
                        // Ensure tip contact reports non-zero pressure even if SDL_PEN_AXIS_PRESSURE
                        // arrives on a subsequent event.
                        self.pen.pressure = PEN_MAX_PRESSURE / 2;
                    }
                }
                SDL_EVENT_PEN_UP => {
                    self.pen.buttons &= !PEN_BUTTON_TIP;
                    self.pen.pressure = 0;
                    if event.ptouch.eraser {
                        self.pen.inverted = true;
                    }
                }
                SDL_EVENT_PEN_AXIS => {
                    let value = event.paxis.value;
                    if value.is_finite() {
                        match event.paxis.axis {
                            SDL_PEN_AXIS_PRESSURE => {
                                let scaled = Self::round_bounded_i32(
                                    value.clamp(0.0, 1.0) * f32::from(PEN_MAX_PRESSURE),
                                );
                                self.pen.pressure = (scaled as u16).min(PEN_MAX_PRESSURE);
                            }
                            SDL_PEN_AXIS_XTILT => {
                                let clamped =
                                    value.clamp(-f32::from(PEN_MAX_TILT), f32::from(PEN_MAX_TILT));
                                self.pen.tilt_x = Self::round_bounded_i32(clamped) as i8;
                            }
                            SDL_PEN_AXIS_YTILT => {
                                let clamped =
                                    value.clamp(-f32::from(PEN_MAX_TILT), f32::from(PEN_MAX_TILT));
                                self.pen.tilt_y = Self::round_bounded_i32(clamped) as i8;
                            }
                            _ => {}
                        }
                    }
                }
                SDL_EVENT_PEN_BUTTON_DOWN => match event.pbutton.button {
                    1 => self.pen.buttons |= PEN_BUTTON_BARREL,
                    2 => self.pen.buttons |= PEN_BUTTON_ERASER,
                    _ => {}
                },
                SDL_EVENT_PEN_BUTTON_UP => match event.pbutton.button {
                    1 => self.pen.buttons &= !PEN_BUTTON_BARREL,
                    2 => self.pen.buttons &= !PEN_BUTTON_ERASER,
                    _ => {}
                },
                _ => {}
            }
        }

        // If tip is not down, pressure must be 0 so hover frames never report phantom contact.
        let pressure = if (self.pen.buttons & PEN_BUTTON_TIP) != 0 {
            self.pen.pressure.min(PEN_MAX_PRESSURE)
        } else {
            0
        };

        self.pen.last_pos = Some((x, y));

        TranslatedPen::Sample(PenSample {
            x,
            y,
            pressure,
            tilt_x: self.pen.tilt_x.clamp(-PEN_MAX_TILT, PEN_MAX_TILT),
            tilt_y: self.pen.tilt_y.clamp(-PEN_MAX_TILT, PEN_MAX_TILT),
            buttons: self.pen.buttons & PEN_BUTTON_MASK,
            flags: self.pen.flags(true),
        })
    }

    /// Translates a keyboard event and queues what it means into `sink`. A key the queue refuses is
    /// not counted as held, one whose release it refuses still is; the Win key of a chord stays held
    /// when only the other key is refused, as on the keyboard. A key that isn't down there can't
    /// come up there, and counts as let go. [`TranslatedKey::ReleaseInput`] queues nothing: the
    /// caller releases what is held.
    pub fn queue_sdl_key(
        &mut self,
        sink: &mut impl KeySink,
        scancode: SDL_Scancode,
        modifiers: SDL_Keymod,
        down: bool,
        repeat: bool,
    ) -> Result<TranslatedKey, WindowError> {
        let was_held = sdl_scancode_to_hid(self.meant_key(scancode, modifiers, down && !repeat).0)
            .is_some_and(|code| self.held_remote_keys.contains(&code));
        let dispatch = self.translate_key_stateful(scancode, modifiers, down, repeat);
        let queue = |sink: &mut _, code, down| match KeySink::queue(sink, code, down) {
            Err(WindowError::InvalidAction) if !down => Ok(()),
            queued => queued,
        };
        for code in dispatch.modifier_releases {
            if queue(sink, code, false).is_err() {
                self.held_remote_keys.insert(code);
            }
        }
        for code in dispatch.modifier_presses {
            if queue(sink, code, true).is_err() {
                self.held_remote_keys.remove(&code);
                // Still to be sent, with the next key of the chord.
                self.pending_smart_gui = Some(code);
            }
        }
        if let TranslatedKey::HidKey { code, down } = dispatch.key {
            if down && !is_hid_modifier(code) {
                self.press_modifiers(sink);
            }
            if let Err(err) = queue(sink, code, down) {
                if was_held {
                    self.held_remote_keys.insert(code);
                } else {
                    self.held_remote_keys.remove(&code);
                }
                return Err(err);
            }
        }
        Ok(dispatch.key)
    }
}

/// Returns true when the chord is `Ctrl+Alt+Shift+R` (left or right modifiers).
pub fn is_release_input_chord(scancode: SDL_Scancode, modifiers: SDL_Keymod) -> bool {
    if scancode != SDL_SCANCODE_R {
        return false;
    }
    let has_ctrl = (modifiers & SDL_KMOD_CTRL) != 0;
    let has_alt = (modifiers & SDL_KMOD_ALT) != 0;
    let has_shift = (modifiers & SDL_KMOD_SHIFT) != 0;
    has_ctrl && has_alt && has_shift
}

/// Returns true when `event` is `SDL_EVENT_PEN_PROXIMITY_OUT` (even if `windowID == 0`).
pub fn is_sdl_pen_proximity_out(event: &SDL_Event) -> bool {
    // SAFETY: `event.r#type` is the common leading discriminant field of the `SDL_Event` union.
    SDL_EventType(unsafe { event.r#type }) == SDL_EVENT_PEN_PROXIMITY_OUT
}

/// Extracts the target SDL window ID from any SDL3 pen/stylus event, returning
/// `None` for non-pen events or events with `windowID == 0`.
pub fn sdl_pen_window_id(event: &SDL_Event) -> Option<u32> {
    // SAFETY: union fields accessed strictly according to `event.r#type`.
    let id = unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_PEN_PROXIMITY_IN | SDL_EVENT_PEN_PROXIMITY_OUT => {
                u32::from(event.pproximity.windowID)
            }
            SDL_EVENT_PEN_MOTION => u32::from(event.pmotion.windowID),
            SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => u32::from(event.ptouch.windowID),
            SDL_EVENT_PEN_AXIS => u32::from(event.paxis.windowID),
            SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                u32::from(event.pbutton.windowID)
            }
            _ => return None,
        }
    };
    (id != 0).then_some(id)
}

/// Returns true when an SDL3 mouse event (`motion`/`button`/`wheel`) was
/// synthesized by SDL from a pen/stylus (`SDL_PEN_MOUSEID`) so callers forwarding
/// native pen telemetry can avoid duplicate pointer/click injection.
pub fn is_synthetic_pen_mouse(which: SDL_MouseID) -> bool {
    which == SDL_PEN_MOUSEID
}

/// Maps an SDL3 mouse button index (`SDL_BUTTON_*`) into the wire protocol's `1..=5` range.
pub fn sdl_mouse_button_to_work(button: u8) -> Option<u16> {
    match i32::from(button) {
        SDL_BUTTON_LEFT => Some(1),
        SDL_BUTTON_MIDDLE => Some(2),
        SDL_BUTTON_RIGHT => Some(3),
        SDL_BUTTON_X1 => Some(4),
        SDL_BUTTON_X2 => Some(5),
        _ => None,
    }
}

/// What a digit or the point on the numeric pad stands for without Num Lock. The 5 has no
/// meaning then.
fn pad_key_without_num_lock(scancode: SDL_Scancode) -> Option<SDL_Scancode> {
    Some(match scancode {
        SDL_SCANCODE_KP_0 => SDL_SCANCODE_INSERT,
        SDL_SCANCODE_KP_1 => SDL_SCANCODE_END,
        SDL_SCANCODE_KP_2 => SDL_SCANCODE_DOWN,
        SDL_SCANCODE_KP_3 => SDL_SCANCODE_PAGEDOWN,
        SDL_SCANCODE_KP_4 => SDL_SCANCODE_LEFT,
        SDL_SCANCODE_KP_5 => SDL_SCANCODE_UNKNOWN,
        SDL_SCANCODE_KP_6 => SDL_SCANCODE_RIGHT,
        SDL_SCANCODE_KP_7 => SDL_SCANCODE_HOME,
        SDL_SCANCODE_KP_8 => SDL_SCANCODE_UP,
        SDL_SCANCODE_KP_9 => SDL_SCANCODE_PAGEUP,
        SDL_SCANCODE_KP_PERIOD => SDL_SCANCODE_DELETE,
        _ => return None,
    })
}

/// Maps an SDL3 scancode directly to its USB HID Usage Page 0x07 code.
/// SDL3 scancode values are defined directly from USB HID Usage Page 0x07, so we
/// filter strictly to the wire-accepted ranges (`0x04..=0xA4` and `0xE0..=0xE7`)
/// while excluding client-local volume/mute keys.
pub fn sdl_scancode_to_hid(scancode: SDL_Scancode) -> Option<u16> {
    if matches!(
        scancode,
        SDL_SCANCODE_MUTE | SDL_SCANCODE_VOLUMEUP | SDL_SCANCODE_VOLUMEDOWN
    ) {
        return None;
    }
    let raw = u16::try_from(scancode.0).ok()?;
    if (0x04..=0xA4).contains(&raw) || (0xE0..=0xE7).contains(&raw) {
        Some(raw)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::workstation::{
        AttachmentResponse, AttachmentResult, FrameStamp, PresentationId, Role, Scope, WorkOffer,
        windows::{
            Incarnation, Rect, Surface, SurfaceFrame, SurfaceKey, SurfaceKind, SurfaceSnapshot,
            WindowId,
        },
    };

    /// The way to a PC that takes every key at once, or leaves it in the queue.
    struct Way<'a> {
        controller: &'a mut WindowController,
        sends: bool,
    }

    impl KeySink for Way<'_> {
        fn holds(&self, code: u16) -> bool {
            self.controller.holds_key(u32::from(code))
        }

        fn queue(&mut self, code: u16, down: bool) -> Result<(), WindowError> {
            let id = self.controller.queue_key(u32::from(code), down)?;
            if self.sends {
                self.controller.dispatch(id)?;
            }
            Ok(())
        }
    }

    fn to_pc(controller: &mut WindowController) -> Way<'_> {
        Way {
            controller,
            sends: true,
        }
    }

    fn into_queue(controller: &mut WindowController) -> Way<'_> {
        Way {
            controller,
            sends: false,
        }
    }

    fn ready_controller() -> (WindowController, SurfaceKey) {
        let mut controller = WindowController::new();
        controller.negotiate(WorkOffer::Compatible);
        let scope = Scope {
            presentation: PresentationId::new(1),
            role: Role::Control,
        };
        let req = controller.begin_attach(scope).unwrap().request;
        controller
            .receive_attachment(AttachmentResponse {
                request: req.request,
                selection_revision: req.selection_revision,
                result: AttachmentResult::Affirmative {
                    generation: 3,
                    isolation_verified: true,
                    scope,
                },
            })
            .unwrap();
        let stamp = FrameStamp {
            generation: 3,
            selection_revision: req.selection_revision,
            presentation: scope.presentation,
        };
        let key = SurfaceKey::new(WindowId::new(10), Incarnation::new(1));
        controller
            .apply_snapshot(SurfaceSnapshot {
                stamp,
                revision: 1,
                surfaces: vec![Surface {
                    key,
                    kind: SurfaceKind::Application,
                    parent: None,
                    modal: false,
                    bounds: Rect {
                        x: 0,
                        y: 0,
                        width: 1920,
                        height: 1080,
                    },
                    scale_pct: 100,
                }],
                focused: Some(key),
            })
            .unwrap();
        controller
            .accept_surface_frame(SurfaceFrame {
                stamp,
                snapshot_revision: 1,
                surface: key,
                revision: 1,
            })
            .unwrap();
        (controller, key)
    }

    #[test]
    fn release_input_shortcut_intercepts_and_releases_held_keys() {
        let (mut controller, _key) = ready_controller();
        let mut translator = WorkInputTranslator::new();

        // Normal key A (HID 0x04) queues and becomes held after dispatch.
        translator
            .queue_sdl_key(
                &mut to_pc(&mut controller),
                SDL_SCANCODE_A,
                SDL_KMOD_NONE,
                true,
                false,
            )
            .unwrap();
        assert_eq!(controller.held_inputs().len(), 1);

        // Ctrl+Alt+Shift+R intercepts locally and releases held keys immediately.
        let mods = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;
        let release = translator
            .queue_sdl_key(
                &mut to_pc(&mut controller),
                SDL_SCANCODE_R,
                mods,
                true,
                false,
            )
            .unwrap();
        assert_eq!(release, TranslatedKey::ReleaseInput);
        translator.release_all_held(&mut controller);
        assert!(translator.is_released_locally());
        assert!(controller.held_inputs().is_empty());

        // Subsequent keys are suppressed until re-engaged.
        assert_eq!(
            translator
                .translate_key_stateful(SDL_SCANCODE_B, SDL_KMOD_NONE, true, false)
                .key,
            TranslatedKey::Ignored
        );
        translator.engage();
        assert_eq!(
            translator
                .translate_key_stateful(SDL_SCANCODE_B, SDL_KMOD_NONE, true, false)
                .key,
            TranslatedKey::HidKey {
                code: 0x05,
                down: true
            }
        );
    }

    #[test]
    fn volume_keys_stay_local_and_mouse_buttons_map_cleanly() {
        assert_eq!(sdl_scancode_to_hid(SDL_SCANCODE_MUTE), None);
        assert_eq!(sdl_scancode_to_hid(SDL_SCANCODE_VOLUMEUP), None);
        assert_eq!(sdl_scancode_to_hid(SDL_SCANCODE_VOLUMEDOWN), None);
        assert_eq!(sdl_scancode_to_hid(SDL_SCANCODE_LCTRL), Some(0xE0));
        assert_eq!(sdl_mouse_button_to_work(SDL_BUTTON_LEFT as u8), Some(1));
        assert_eq!(sdl_mouse_button_to_work(SDL_BUTTON_X2 as u8), Some(5));
        assert_eq!(sdl_mouse_button_to_work(99), None);
    }

    #[test]
    fn shortcut_policy_enforces_release_invariant() {
        let mut translator = WorkInputTranslator::new();
        let release_mods = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;

        // Disabling system shortcut forwarding keeps Alt+Tab local, while Ctrl+Alt+Shift+R
        // ALWAYS resolves to ReleaseInput.
        translator.shortcut_policy_mut().forward_system_shortcuts = false;
        assert_eq!(
            translator
                .translate_key_stateful(SDL_SCANCODE_TAB, SDL_KMOD_LALT, true, false)
                .key,
            TranslatedKey::Ignored
        );
        assert_eq!(
            translator
                .translate_key_stateful(SDL_SCANCODE_R, release_mods, true, false)
                .key,
            TranslatedKey::ReleaseInput
        );

        // Released locally, ReleaseInput still triggers.
        let (mut controller, _) = ready_controller();
        let _ = translator.release_all_held(&mut controller);
        assert_eq!(
            translator
                .translate_key_stateful(SDL_SCANCODE_R, release_mods, true, false)
                .key,
            TranslatedKey::ReleaseInput
        );
    }

    #[test]
    fn native_wheel_ticks_scale_clamp_flip_and_suppress_when_released() {
        let mut translator = WorkInputTranslator::new();

        // Standard single notch up/right maps cleanly to 120 WHEEL_DELTA ticks.
        assert_eq!(
            translator.translate_wheel_ticks(1.0, 2.0, false),
            Some((120, 240))
        );
        // Flipped (natural scroll) negates both axes.
        assert_eq!(
            translator.translate_wheel_ticks(1.0, 2.0, true),
            Some((-120, -240))
        );
        // High-resolution smooth trackpad ticks never vanish to 0 when above threshold.
        assert_eq!(
            translator.translate_wheel_ticks(0.002, -0.002, false),
            Some((1, -1))
        );
        // Zero and non-finite deltas are cleanly ignored.
        assert_eq!(translator.translate_wheel_ticks(0.0, 0.0, false), None);
        assert_eq!(translator.translate_wheel_ticks(f32::NAN, 1.0, false), None);
        assert_eq!(
            translator.translate_wheel_ticks(0.0, f32::INFINITY, false),
            None
        );
        // Huge deltas clamp safely to i16 bounds without overflow.
        assert_eq!(
            translator.translate_wheel_ticks(1000.0, -1000.0, false),
            Some((i16::MAX, i16::MIN))
        );

        // Local input release suppresses all wheel ticks.
        let (mut controller, _) = ready_controller();
        let _ = translator.release_all_held(&mut controller);
        assert_eq!(translator.translate_wheel_ticks(1.0, 1.0, false), None);
        translator.engage();
        assert_eq!(
            translator.translate_wheel_ticks(0.0, -1.0, false),
            Some((0, -120))
        );
    }

    fn zero_sdl_event() -> SDL_Event {
        // SAFETY: SDL_Event is a plain C union of integer/float POD fields.
        unsafe { std::mem::zeroed() }
    }

    #[test]
    fn pen_translation_tracks_pressure_tilt_buttons_eraser_proximity_and_release() {
        let mut translator = WorkInputTranslator::new();
        let map = |x: f32, y: f32| -> Option<(u32, u32)> {
            if (0.0..=1920.0).contains(&x) && (0.0..=1080.0).contains(&y) {
                Some((x.round() as u32, y.round() as u32))
            } else {
                None
            }
        };

        // 1. Hover motion in range -> pressure 0, IN_RANGE flag set.
        let mut hover = zero_sdl_event();
        hover.pmotion.r#type = SDL_EVENT_PEN_MOTION;
        hover.pmotion.timestamp = 1;
        hover.pmotion.windowID = SDL_WindowID(7);
        hover.pmotion.which = SDL_PenID(42);
        hover.pmotion.pen_state = SDL_PenInputFlags(0);
        hover.pmotion.x = 100.0;
        hover.pmotion.y = 200.0;
        assert_eq!(sdl_pen_window_id(&hover), Some(7));
        assert!(is_synthetic_pen_mouse(SDL_PEN_MOUSEID));
        assert!(!is_synthetic_pen_mouse(SDL_MouseID(1)));
        match translator.translate_sdl_pen(&hover, map) {
            TranslatedPen::Sample(s) => {
                assert_eq!((s.x, s.y), (100, 200));
                assert_eq!(s.pressure, 0);
                assert_eq!(s.buttons, 0);
                assert_eq!(s.flags, PEN_FLAG_IN_RANGE);
            }
            _ => panic!("expected hover pen sample"),
        }
        assert!(translator.has_active_pen());

        // 2. Pen down -> TIP button and fallback non-zero pressure; eraser tip sets INVERTED.
        let mut down = zero_sdl_event();
        down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        down.ptouch.timestamp = 2;
        down.ptouch.windowID = SDL_WindowID(7);
        down.ptouch.which = SDL_PenID(42);
        down.ptouch.pen_state = SDL_PEN_INPUT_DOWN | SDL_PEN_INPUT_ERASER_TIP;
        down.ptouch.x = 120.0;
        down.ptouch.y = 240.0;
        down.ptouch.eraser = true;
        down.ptouch.down = true;
        match translator.translate_sdl_pen(&down, map) {
            TranslatedPen::Sample(s) => {
                assert_eq!((s.x, s.y), (120, 240));
                assert_eq!(s.pressure, PEN_MAX_PRESSURE / 2);
                assert_eq!(s.buttons, PEN_BUTTON_TIP);
                assert_eq!(s.flags, PEN_FLAG_IN_RANGE | PEN_FLAG_INVERTED);
            }
            _ => panic!("expected down pen sample"),
        }

        // 3. Pressure & tilt axes clamp cleanly to PEN_MAX_PRESSURE (1024) and +-PEN_MAX_TILT (90).
        let mut axis_p = zero_sdl_event();
        axis_p.paxis.r#type = SDL_EVENT_PEN_AXIS;
        axis_p.paxis.timestamp = 3;
        axis_p.paxis.windowID = SDL_WindowID(7);
        axis_p.paxis.which = SDL_PenID(42);
        axis_p.paxis.pen_state = SDL_PEN_INPUT_DOWN;
        axis_p.paxis.x = 125.0;
        axis_p.paxis.y = 245.0;
        axis_p.paxis.axis = SDL_PEN_AXIS_PRESSURE;
        axis_p.paxis.value = 1.5; // exceeds 1.0 -> clamps to 1024
        match translator.translate_sdl_pen(&axis_p, map) {
            TranslatedPen::Sample(s) => assert_eq!(s.pressure, PEN_MAX_PRESSURE),
            _ => panic!("expected pressure axis sample"),
        }

        let mut axis_tx = zero_sdl_event();
        axis_tx.paxis.r#type = SDL_EVENT_PEN_AXIS;
        axis_tx.paxis.timestamp = 4;
        axis_tx.paxis.windowID = SDL_WindowID(7);
        axis_tx.paxis.which = SDL_PenID(42);
        axis_tx.paxis.pen_state = SDL_PEN_INPUT_DOWN;
        axis_tx.paxis.x = 125.0;
        axis_tx.paxis.y = 245.0;
        axis_tx.paxis.axis = SDL_PEN_AXIS_XTILT;
        axis_tx.paxis.value = -135.0; // clamps to -90
        match translator.translate_sdl_pen(&axis_tx, map) {
            TranslatedPen::Sample(s) => assert_eq!(s.tilt_x, -PEN_MAX_TILT),
            _ => panic!("expected xtilt sample"),
        }

        let mut axis_ty = zero_sdl_event();
        axis_ty.paxis.r#type = SDL_EVENT_PEN_AXIS;
        axis_ty.paxis.timestamp = 5;
        axis_ty.paxis.windowID = SDL_WindowID(7);
        axis_ty.paxis.which = SDL_PenID(42);
        axis_ty.paxis.pen_state = SDL_PEN_INPUT_DOWN;
        axis_ty.paxis.x = 125.0;
        axis_ty.paxis.y = 245.0;
        axis_ty.paxis.axis = SDL_PEN_AXIS_YTILT;
        axis_ty.paxis.value = 44.6;
        match translator.translate_sdl_pen(&axis_ty, map) {
            TranslatedPen::Sample(s) => assert_eq!(s.tilt_y, 45),
            _ => panic!("expected ytilt sample"),
        }

        // 4. Barrel button down + secondary pen ignored while primary is active.
        let mut barrel = zero_sdl_event();
        barrel.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        barrel.pbutton.timestamp = 6;
        barrel.pbutton.windowID = SDL_WindowID(7);
        barrel.pbutton.which = SDL_PenID(42);
        barrel.pbutton.pen_state = SDL_PEN_INPUT_DOWN | SDL_PEN_INPUT_BUTTON_1;
        barrel.pbutton.x = 130.0;
        barrel.pbutton.y = 250.0;
        barrel.pbutton.button = 1;
        barrel.pbutton.down = true;
        match translator.translate_sdl_pen(&barrel, map) {
            TranslatedPen::Sample(s) => {
                assert_eq!(s.buttons, PEN_BUTTON_TIP | PEN_BUTTON_BARREL);
            }
            _ => panic!("expected barrel button sample"),
        }

        let mut secondary = hover;
        secondary.pmotion.which = SDL_PenID(99);
        assert!(matches!(
            translator.translate_sdl_pen(&secondary, map),
            TranslatedPen::Ignored
        ));

        // 5. Out-of-bounds black bar returns Ignored without panicking.
        let mut black_bar = hover;
        black_bar.pmotion.x = -50.0;
        assert!(matches!(
            translator.translate_sdl_pen(&black_bar, map),
            TranslatedPen::Ignored
        ));

        // 6. Pen up drops TIP & zeroes pressure cleanly.
        let mut up = down;
        up.ptouch.r#type = SDL_EVENT_PEN_UP;
        up.ptouch.pen_state = SDL_PenInputFlags(0);
        up.ptouch.down = false;
        up.ptouch.eraser = false;
        match translator.translate_sdl_pen(&up, map) {
            TranslatedPen::Sample(s) => {
                assert_eq!(s.pressure, 0);
                assert_eq!(s.buttons, 0);
                assert_eq!(s.flags, PEN_FLAG_IN_RANGE);
            }
            _ => panic!("expected pen up sample"),
        }

        // 7. Proximity out yields clean zero-pressure out-of-range sample and clears tracking.
        let mut prox_out = zero_sdl_event();
        prox_out.pproximity.r#type = SDL_EVENT_PEN_PROXIMITY_OUT;
        prox_out.pproximity.timestamp = 8;
        prox_out.pproximity.windowID = SDL_WindowID(7);
        prox_out.pproximity.which = SDL_PenID(42);
        assert_eq!(sdl_pen_window_id(&prox_out), Some(7));
        match translator.translate_sdl_pen(&prox_out, map) {
            TranslatedPen::ProximityOut {
                out_of_range_sample: Some(s),
            } => {
                assert_eq!(s.pressure, 0);
                assert_eq!(s.buttons, 0);
                assert_eq!(s.flags & PEN_FLAG_IN_RANGE, 0);
            }
            _ => panic!("expected proximity-out sample"),
        }
        assert!(!translator.has_active_pen());

        // 8. Local release clears pen and ignores subsequent pen events until re-engaged.
        assert!(matches!(
            translator.translate_sdl_pen(&down, map),
            TranslatedPen::Sample(_)
        ));
        assert!(translator.has_active_pen());
        let (mut controller, _) = ready_controller();
        let _ = translator.release_all_held(&mut controller);
        assert!(!translator.has_active_pen());
        assert!(matches!(
            translator.translate_sdl_pen(&down, map),
            TranslatedPen::Ignored
        ));
    }

    #[test]
    fn pen_up_outside_content_and_windowless_proximity_out_emit_terminal_lift() {
        let mut translator = WorkInputTranslator::new();
        let map = |x: f32, y: f32| -> Option<(u32, u32)> {
            if (0.0..=1920.0).contains(&x) && (0.0..=1080.0).contains(&y) {
                Some((x.round() as u32, y.round() as u32))
            } else {
                None
            }
        };

        // Press down inside content area.
        let mut down = zero_sdl_event();
        down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        down.ptouch.windowID = SDL_WindowID(7);
        down.ptouch.which = SDL_PenID(11);
        down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        down.ptouch.x = 300.0;
        down.ptouch.y = 400.0;
        down.ptouch.down = true;
        assert!(matches!(
            translator.translate_sdl_pen(&down, map),
            TranslatedPen::Sample(s) if s.x == 300 && s.y == 400 && (s.buttons & PEN_BUTTON_TIP) != 0
        ));

        // Lift pen OUTSIDE content area (e.g. black bar / window border): must emit terminal lift at last_pos!
        let mut up_outside = down;
        up_outside.ptouch.r#type = SDL_EVENT_PEN_UP;
        up_outside.ptouch.pen_state = SDL_PenInputFlags(0);
        up_outside.ptouch.x = -120.0;
        up_outside.ptouch.y = 5000.0;
        up_outside.ptouch.down = false;
        match translator.translate_sdl_pen(&up_outside, map) {
            TranslatedPen::Sample(s) => {
                assert_eq!((s.x, s.y), (300, 400));
                assert_eq!(s.pressure, 0);
                assert_eq!(s.buttons, 0);
            }
            _ => panic!("PEN_UP outside content area must emit terminal lift at last_pos"),
        }

        // Windowless PEN_PROXIMITY_OUT (windowID == 0) must still be recognized and emit lift.
        let mut prox_out = zero_sdl_event();
        prox_out.pproximity.r#type = SDL_EVENT_PEN_PROXIMITY_OUT;
        prox_out.pproximity.windowID = SDL_WindowID(0);
        prox_out.pproximity.which = SDL_PenID(11);
        assert!(is_sdl_pen_proximity_out(&prox_out));
        assert_eq!(sdl_pen_window_id(&prox_out), None);
        match translator.translate_sdl_pen(&prox_out, map) {
            TranslatedPen::ProximityOut {
                out_of_range_sample: Some(s),
            } => {
                assert_eq!((s.x, s.y), (300, 400));
                assert_eq!(s.pressure, 0);
                assert_eq!(s.buttons, 0);
                assert_eq!(s.flags & PEN_FLAG_IN_RANGE, 0);
            }
            _ => panic!("windowless proximity-out must emit out-of-range lift"),
        }
        assert!(!translator.has_active_pen());

        // take_pen_lift_sample emits clean lift on focus loss / revocation.
        assert!(matches!(
            translator.translate_sdl_pen(&down, map),
            TranslatedPen::Sample(_)
        ));
        let lift = translator.take_pen_lift_sample().expect("lift sample");
        assert_eq!((lift.x, lift.y), (300, 400));
        assert_eq!(lift.pressure, 0);
        assert_eq!(lift.buttons, 0);
        assert_eq!(lift.flags & PEN_FLAG_IN_RANGE, 0);
        assert!(!translator.has_active_pen());
    }

    #[test]
    fn shortcut_modes_route_local_remote_and_smart_chords_cleanly() {
        let release_mods = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;

        // Remote forwards all chords (except Ctrl+Alt+Shift+R and volume).
        let remote = WorkShortcutPolicy::with_mode(WorkShortcutMode::Remote);
        assert_eq!(remote.effective_mode(), WorkShortcutMode::Remote);
        assert_eq!(
            remote.evaluate(SDL_SCANCODE_TAB, SDL_KMOD_LALT, true, false, false),
            WorkShortcutDecision::ForwardToWorkstation
        );
        assert_eq!(
            remote.evaluate(SDL_SCANCODE_TAB, SDL_KMOD_LGUI, true, false, false),
            WorkShortcutDecision::ForwardToWorkstation
        );
        assert_eq!(
            remote.evaluate(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false, false),
            WorkShortcutDecision::ForwardToWorkstation
        );
        assert_eq!(
            remote.evaluate(SDL_SCANCODE_R, release_mods, true, false, false),
            WorkShortcutDecision::ReleaseInput
        );

        // Local keeps Alt+Tab, Win+Tab, Ctrl+Alt+Del, bare Win, and Win+E local.
        let local = WorkShortcutPolicy::with_mode(WorkShortcutMode::Local);
        assert_eq!(local.effective_mode(), WorkShortcutMode::Local);
        assert!(!local.forward_system_shortcuts);
        for (sc, mods) in [
            (SDL_SCANCODE_TAB, SDL_KMOD_LALT),
            (SDL_SCANCODE_TAB, SDL_KMOD_LGUI),
            (SDL_SCANCODE_DELETE, SDL_KMOD_LCTRL | SDL_KMOD_LALT),
            (SDL_SCANCODE_LGUI, SDL_KMOD_NONE),
            (SDL_SCANCODE_E, SDL_KMOD_LGUI),
        ] {
            assert_eq!(
                local.evaluate(sc, mods, true, false, false),
                WorkShortcutDecision::LocalOnly
            );
        }

        // Smart forwards Win+Arrow / Win+E / Win+R, while keeping Alt+Tab, Win+Tab,
        // Ctrl+Alt+Del, and bare Win local.
        let smart = WorkShortcutPolicy::with_mode(WorkShortcutMode::Smart);
        assert_eq!(smart.effective_mode(), WorkShortcutMode::Smart);
        assert!(smart.forward_system_shortcuts);
        for (sc, mods) in [
            (SDL_SCANCODE_LEFT, SDL_KMOD_LGUI),
            (SDL_SCANCODE_RIGHT, SDL_KMOD_LGUI),
            (SDL_SCANCODE_E, SDL_KMOD_LGUI),
            (SDL_SCANCODE_R, SDL_KMOD_LGUI),
        ] {
            assert_eq!(
                smart.evaluate(sc, mods, true, false, false),
                WorkShortcutDecision::ForwardToWorkstation
            );
        }
        for (sc, mods) in [
            (SDL_SCANCODE_TAB, SDL_KMOD_LALT),
            (SDL_SCANCODE_TAB, SDL_KMOD_LGUI),
            (SDL_SCANCODE_DELETE, SDL_KMOD_LCTRL | SDL_KMOD_LALT),
            (SDL_SCANCODE_LGUI, SDL_KMOD_NONE),
            (SDL_SCANCODE_RGUI, SDL_KMOD_NONE),
        ] {
            assert_eq!(
                smart.evaluate(sc, mods, true, false, false),
                WorkShortcutDecision::LocalOnly
            );
        }

        // Backward compat: setting forward_system_shortcuts = false overrides mode to Local.
        let mut policy = WorkShortcutPolicy::with_mode(WorkShortcutMode::Smart);
        policy.forward_system_shortcuts = false;
        assert_eq!(policy.effective_mode(), WorkShortcutMode::Local);
        assert_eq!(
            policy.evaluate(SDL_SCANCODE_E, SDL_KMOD_LGUI, true, false, false),
            WorkShortcutDecision::LocalOnly
        );
    }

    #[test]
    fn a_key_held_since_the_last_window_needs_a_new_press() {
        let (mut controller, _key) = ready_controller();
        let mut translator = WorkInputTranslator::new();
        let enter = |translator: &mut WorkInputTranslator, down, repeat| {
            translator
                .translate_key_stateful(SDL_SCANCODE_RETURN, SDL_KMOD_NONE, down, repeat)
                .key
        };
        let sent = |down| TranslatedKey::HidKey { code: 0x28, down };
        assert_eq!(enter(&mut translator, true, false), sent(true));
        assert_eq!(enter(&mut translator, true, true), sent(true));

        // The window closed with Enter still down, and the next one took input.
        let _ = translator.release_all_held(&mut controller);
        translator.engage();
        for _ in 0..2 {
            assert_eq!(enter(&mut translator, true, true), TranslatedKey::Ignored);
        }
        assert!(translator.held_remote_keys().is_empty());
        assert_eq!(enter(&mut translator, true, false), sent(true));
        assert_eq!(enter(&mut translator, true, true), sent(true));
        assert_eq!(enter(&mut translator, false, false), sent(false));
    }

    #[test]
    fn held_remote_keys_release_out_of_order_and_across_policy_toggle_without_sticking() {
        let mut translator = WorkInputTranslator::new();
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Remote);

        // Press Win+E remotely.
        let lgui_down =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        assert_eq!(
            lgui_down.key,
            TranslatedKey::HidKey {
                code: 0xE3,
                down: true
            }
        );
        let e_down = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, true, false);
        assert_eq!(
            e_down.key,
            TranslatedKey::HidKey {
                code: 0x08,
                down: true
            }
        );
        assert_eq!(translator.held_remote_keys().len(), 2);

        // Policy switches to Local mid-chord, then Win is released before E.
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Local);
        let lgui_up =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, false, false);
        assert_eq!(
            lgui_up.key,
            TranslatedKey::HidKey {
                code: 0xE3,
                down: false
            }
        );
        let e_up = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, false, false);
        assert_eq!(
            e_up.key,
            TranslatedKey::HidKey {
                code: 0x08,
                down: false
            }
        );
        assert!(translator.held_remote_keys().is_empty());

        // Hold Alt remotely, switch to Smart, and press Alt+Tab: local intercept must emit
        // release for the held Alt modifier so it never stays stuck remotely.
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Smart);
        let alt_down =
            translator.translate_key_stateful(SDL_SCANCODE_LALT, SDL_KMOD_NONE, true, false);
        assert_eq!(
            alt_down.key,
            TranslatedKey::HidKey {
                code: 0xE2,
                down: true
            }
        );
        let tab_intercept =
            translator.translate_key_stateful(SDL_SCANCODE_TAB, SDL_KMOD_LALT, true, false);
        assert_eq!(tab_intercept.key, TranslatedKey::Ignored);
        assert_eq!(tab_intercept.modifier_releases, vec![0xE2]);
        assert!(translator.held_remote_keys().is_empty());

        // Also verify queue_sdl_key queues the held modifier release onto WindowController.
        let (mut controller, _) = ready_controller();
        translator
            .queue_sdl_key(
                &mut to_pc(&mut controller),
                SDL_SCANCODE_LALT,
                SDL_KMOD_NONE,
                true,
                false,
            )
            .unwrap();
        assert_eq!(controller.held_inputs().len(), 1);
        let tab = translator
            .queue_sdl_key(
                &mut to_pc(&mut controller),
                SDL_SCANCODE_TAB,
                SDL_KMOD_LALT,
                true,
                false,
            )
            .unwrap();
        assert_eq!(tab, TranslatedKey::Ignored);
        assert!(controller.held_inputs().is_empty());
        assert!(translator.held_remote_keys().is_empty());
    }

    #[test]
    fn smart_mode_buffers_gui_for_remote_chords_and_keeps_bare_win_and_win_tab_local() {
        let mut translator = WorkInputTranslator::new();
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Smart);

        // 1. Bare Win tap stays completely local (zero remote keys emitted).
        let bare_down =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        assert_eq!(bare_down.key, TranslatedKey::Ignored);
        assert!(bare_down.modifier_presses.is_empty());
        assert!(bare_down.modifier_releases.is_empty());
        assert!(translator.held_remote_keys().is_empty());
        let bare_up =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, false, false);
        assert_eq!(bare_up.key, TranslatedKey::Ignored);
        assert!(translator.held_remote_keys().is_empty());

        // 2. Win+E buffers LGUI down, then flushes LGUI down ahead of E down so remote PC
        //    receives Win+E instead of a bare 'e', and releases both cleanly on key-up.
        let gui_down =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        assert_eq!(gui_down.key, TranslatedKey::Ignored);
        let e_down = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, true, false);
        assert_eq!(e_down.modifier_presses, vec![0xE3]);
        assert_eq!(
            e_down.key,
            TranslatedKey::HidKey {
                code: 0x08,
                down: true
            }
        );
        assert!(translator.held_remote_keys().contains(&0xE3));
        assert!(translator.held_remote_keys().contains(&0x08));

        // Release LGUI first, then E (out-of-order): both emit key-up and clear cleanly.
        let gui_up =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, false, false);
        assert_eq!(
            gui_up.key,
            TranslatedKey::HidKey {
                code: 0xE3,
                down: false
            }
        );
        let e_up = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_NONE, false, false);
        assert_eq!(
            e_up.key,
            TranslatedKey::HidKey {
                code: 0x08,
                down: false
            }
        );
        assert!(translator.held_remote_keys().is_empty());

        // 3. Win+Arrow (Right) flushes RGUI down before Right Arrow.
        let rgui_down =
            translator.translate_key_stateful(SDL_SCANCODE_RGUI, SDL_KMOD_NONE, true, false);
        assert_eq!(rgui_down.key, TranslatedKey::Ignored);
        let right_down =
            translator.translate_key_stateful(SDL_SCANCODE_RIGHT, SDL_KMOD_RGUI, true, false);
        assert_eq!(right_down.modifier_presses, vec![0xE7]);
        assert_eq!(
            right_down.key,
            TranslatedKey::HidKey {
                code: 0x4F,
                down: true
            }
        );
        let _ = translator.translate_key_stateful(SDL_SCANCODE_RIGHT, SDL_KMOD_RGUI, false, false);
        let rgui_up =
            translator.translate_key_stateful(SDL_SCANCODE_RGUI, SDL_KMOD_NONE, false, false);
        assert_eq!(
            rgui_up.key,
            TranslatedKey::HidKey {
                code: 0xE7,
                down: false
            }
        );
        assert!(translator.held_remote_keys().is_empty());

        // 4. Win+Tab discards buffered LGUI and stays completely local.
        let _ = translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        let tab_down =
            translator.translate_key_stateful(SDL_SCANCODE_TAB, SDL_KMOD_LGUI, true, false);
        assert_eq!(tab_down.key, TranslatedKey::Ignored);
        assert!(tab_down.modifier_presses.is_empty());
        assert!(translator.held_remote_keys().is_empty());
        let tab_up =
            translator.translate_key_stateful(SDL_SCANCODE_TAB, SDL_KMOD_LGUI, false, false);
        assert_eq!(tab_up.key, TranslatedKey::Ignored);
        let gui_up2 =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, false, false);
        assert_eq!(gui_up2.key, TranslatedKey::Ignored);

        // 5. Missed LGUI-up followed by plain 'a' (no GUI modifier) discards stale buffered LGUI.
        let _ = translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        let a_down = translator.translate_key_stateful(SDL_SCANCODE_A, SDL_KMOD_NONE, true, false);
        assert!(a_down.modifier_presses.is_empty());
        assert_eq!(
            a_down.key,
            TranslatedKey::HidKey {
                code: 0x04,
                down: true
            }
        );
        assert!(!translator.held_remote_keys().contains(&0xE3));
    }

    #[test]
    fn smart_gui_survives_local_volume_keys_and_ignores_unmapped_keys() {
        let mut translator = WorkInputTranslator::new();
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Smart);

        // 1. Win + local Volume Up + E still flushes LGUI ahead of E (Win+E).
        let gui_down =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        assert_eq!(gui_down.key, TranslatedKey::Ignored);
        assert!(gui_down.modifier_presses.is_empty());

        let vol_down =
            translator.translate_key_stateful(SDL_SCANCODE_VOLUMEUP, SDL_KMOD_LGUI, true, false);
        assert_eq!(vol_down.key, TranslatedKey::Ignored);
        assert!(vol_down.modifier_presses.is_empty());
        assert!(translator.held_remote_keys().is_empty());

        let vol_up =
            translator.translate_key_stateful(SDL_SCANCODE_VOLUMEUP, SDL_KMOD_LGUI, false, false);
        assert_eq!(vol_up.key, TranslatedKey::Ignored);

        let e_down = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, true, false);
        assert_eq!(e_down.modifier_presses, vec![0xE3]);
        assert_eq!(
            e_down.key,
            TranslatedKey::HidKey {
                code: 0x08,
                down: true
            }
        );
        assert!(translator.held_remote_keys().contains(&0xE3));
        assert!(translator.held_remote_keys().contains(&0x08));

        let _ = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, false, false);
        let gui_up =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, false, false);
        assert_eq!(
            gui_up.key,
            TranslatedKey::HidKey {
                code: 0xE3,
                down: false
            }
        );
        assert!(translator.held_remote_keys().is_empty());

        // 2. Win + unmapped scancode (code.is_none()) must NEVER emit an orphaned remote Win key
        //    and must keep pending_smart_gui intact for a subsequent mapped key.
        let _ = translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, true, false);
        let unmapped = SDL_Scancode(400);
        assert_eq!(sdl_scancode_to_hid(unmapped), None);
        let unmapped_down = translator.translate_key_stateful(unmapped, SDL_KMOD_LGUI, true, false);
        assert_eq!(unmapped_down.key, TranslatedKey::Ignored);
        assert!(
            unmapped_down.modifier_presses.is_empty(),
            "unmapped key must not emit an orphaned remote Win press"
        );
        assert!(translator.held_remote_keys().is_empty());

        let e_after_unmapped =
            translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, true, false);
        assert_eq!(e_after_unmapped.modifier_presses, vec![0xE3]);
        assert_eq!(
            e_after_unmapped.key,
            TranslatedKey::HidKey {
                code: 0x08,
                down: true
            }
        );
        let _ = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_LGUI, false, false);
        let _ = translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, false, false);
        assert!(translator.held_remote_keys().is_empty());
    }

    #[test]
    fn out_of_bounds_pen_down_does_not_latch_tip_or_pressure() {
        let mut translator = WorkInputTranslator::new();
        let down = SDL_Event {
            ptouch: SDL_PenTouchEvent {
                r#type: SDL_EVENT_PEN_DOWN,
                which: SDL_PenID(7),
                pen_state: SDL_PEN_INPUT_DOWN,
                x: -10.0,
                y: 20.0,
                eraser: false,
                down: true,
                ..Default::default()
            },
        };
        assert!(matches!(
            translator.translate_sdl_pen(&down, |_, _| None),
            TranslatedPen::Ignored
        ));
        assert!(!translator.has_active_pen());

        let hover = SDL_Event {
            pmotion: SDL_PenMotionEvent {
                r#type: SDL_EVENT_PEN_MOTION,
                which: SDL_PenID(7),
                pen_state: SDL_PenInputFlags(0),
                x: 100.0,
                y: 120.0,
                ..Default::default()
            },
        };
        match translator.translate_sdl_pen(&hover, |x, y| Some((x as u32, y as u32))) {
            TranslatedPen::Sample(s) => {
                assert_eq!(s.pressure, 0);
                assert_eq!(s.buttons & PEN_BUTTON_TIP, 0);
                assert_eq!((s.x, s.y), (100, 120));
            }
            _ => panic!("expected in-bounds hover sample"),
        }
    }

    #[test]
    fn a_refused_key_leaves_what_is_held_as_the_pc_has_it() {
        let mut translator = WorkInputTranslator::new();
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Smart);
        let (mut controller, _surface) = ready_controller();
        translator
            .queue_sdl_key(
                &mut to_pc(&mut controller),
                SDL_SCANCODE_LALT,
                SDL_KMOD_NONE,
                true,
                false,
            )
            .unwrap();
        // Press LGUI (deferred in Smart mode).
        assert_eq!(
            translator.queue_sdl_key(
                &mut into_queue(&mut controller),
                SDL_SCANCODE_LGUI,
                SDL_KMOD_NONE,
                true,
                false,
            ),
            Ok(TranslatedKey::Ignored)
        );
        // Fill the pending input queue to capacity, then free exactly one slot so LGUI down
        // succeeds and E down fails with QueueFull.
        let mut first = None;
        while let Ok(id) = controller.queue_key(0x04, true) {
            if first.is_none() {
                first = Some(id);
            }
        }
        let freed = first.expect("queued at least one key");
        controller.dispatch(freed).unwrap();
        assert!(
            translator
                .queue_sdl_key(
                    &mut into_queue(&mut controller),
                    SDL_SCANCODE_E,
                    SDL_KMOD_LGUI,
                    true,
                    false,
                )
                .is_err()
        );
        // The PC gets the LGUI press that went in, so it counts as held; E does not.
        assert!(translator.held_remote_keys().contains(&0xE3));
        assert!(!translator.held_remote_keys().contains(&0x08));

        // With LGUI refused too, the next E of the chord brings it along again.
        translator.held_remote_keys.clear();
        translator.pending_smart_gui = Some(0xE3);
        assert!(
            translator
                .queue_sdl_key(
                    &mut into_queue(&mut controller),
                    SDL_SCANCODE_E,
                    SDL_KMOD_LGUI,
                    true,
                    false,
                )
                .is_err()
        );
        assert!(translator.held_remote_keys().is_empty());
        assert_eq!(translator.pending_smart_gui, Some(0xE3));

        // A release the queue refuses stays held, so releasing all input still sends it.
        translator.held_remote_keys.insert(0xE2);
        translator
            .queue_sdl_key(
                &mut into_queue(&mut controller),
                SDL_SCANCODE_TAB,
                SDL_KMOD_LALT,
                true,
                false,
            )
            .unwrap();
        assert!(translator.held_remote_keys().contains(&0xE2));
    }

    /// Keys as they come out, and which of them are down there.
    #[derive(Default)]
    struct Keys {
        log: Vec<(u16, bool)>,
        down: BTreeSet<u16>,
    }

    impl KeySink for Keys {
        fn holds(&self, code: u16) -> bool {
            self.down.contains(&code)
        }

        fn queue(&mut self, code: u16, down: bool) -> Result<(), WindowError> {
            if down {
                self.down.insert(code);
            } else if !self.down.remove(&code) {
                return Err(WindowError::InvalidAction);
            }
            self.log.push((code, down));
            Ok(())
        }
    }

    /// The window had no input for a moment. A Shift that went down before it writes a capital
    /// after it, and Ctrl+S doesn't write an S into the text.
    #[test]
    fn a_modifier_held_through_a_gap_goes_down_again_with_the_next_key_only() {
        let (mut controller, _surface) = ready_controller();
        let mut translator = WorkInputTranslator::new();
        let mut pc = Keys::default();
        let key = |translator: &mut WorkInputTranslator, pc: &mut Keys, scancode, down| {
            translator
                .queue_sdl_key(pc, scancode, SDL_KMOD_NONE, down, false)
                .unwrap();
        };
        for scancode in [SDL_SCANCODE_LSHIFT, SDL_SCANCODE_LALT, SDL_SCANCODE_A] {
            key(&mut translator, &mut pc, scancode, true);
        }
        translator.let_go(&mut controller);
        assert!(!translator.is_released_locally());
        let mut pc = Keys::default();
        // Somebody still holds the A. It writes nothing until it is pressed again.
        translator
            .queue_sdl_key(&mut pc, SDL_SCANCODE_A, SDL_KMOD_NONE, true, true)
            .unwrap();
        // Neither the A nor the Alt is down there any more.
        for scancode in [SDL_SCANCODE_A, SDL_SCANCODE_LALT] {
            key(&mut translator, &mut pc, scancode, false);
        }
        assert_eq!(pc.log, []);
        key(&mut translator, &mut pc, SDL_SCANCODE_B, true);
        key(&mut translator, &mut pc, SDL_SCANCODE_C, true);
        assert_eq!(pc.log, [(0xE1, true), (0x05, true), (0x06, true)]);
        for scancode in [SDL_SCANCODE_LSHIFT, SDL_SCANCODE_B, SDL_SCANCODE_C] {
            key(&mut translator, &mut pc, scancode, false);
        }
        assert_eq!(pc.log[3..], [(0xE1, false), (0x05, false), (0x06, false)]);
        assert!(translator.held_remote_keys().is_empty());
        translator.press_modifiers(&mut pc);
        assert_eq!(pc.log.len(), 6);
    }

    #[test]
    fn right_alt_is_gui_for_work_chords_and_releases_the_key_that_went_down() {
        let mut input = WorkInputTranslator::new();
        let hid = |code, down| TranslatedKey::HidKey { code, down };
        for mode in [WorkShortcutMode::Smart, WorkShortcutMode::Remote] {
            input.shortcut_policy_mut().set_mode(mode);
            input.set_right_alt_as_meta(true);
            let smart = mode == WorkShortcutMode::Smart;
            let alt = input.translate_key_stateful(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, false);
            assert_eq!(
                alt.key,
                if smart {
                    TranslatedKey::Ignored
                } else {
                    hid(0xe7, true)
                }
            );
            input.set_right_alt_as_meta(false);
            for (scan, code) in [(SDL_SCANCODE_C, 6), (SDL_SCANCODE_V, 25)] {
                for down in [true, false] {
                    let event = input.translate_key_stateful(scan, SDL_KMOD_RALT, down, false);
                    assert_eq!(event.key, hid(code, down));
                    if smart && down && code == 6 {
                        assert_eq!(event.modifier_presses, [0xe7]);
                    }
                    assert!(input.held_remote_keys().contains(&0xe7));
                    assert!(!input.held_remote_keys().contains(&0xe6));
                }
            }
            let up = input.translate_key_stateful(SDL_SCANCODE_RALT, SDL_KMOD_NONE, false, false);
            assert_eq!(up.key, hid(0xe7, false));
            assert!(input.held_remote_keys().is_empty());
        }
        input.set_right_alt_as_meta(false);
        let plain = input.translate_key_stateful(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, false);
        assert_eq!(plain.key, hid(0xe6, true));
    }

    /// nightjar#311: a game stream swapped Command and Option, a Work window did not.
    #[test]
    fn swapped_command_and_option_reach_the_workstation_as_alt_and_win() {
        let mut translator = WorkInputTranslator::new();
        translator.set_swap_macos_modifiers(true);
        let hid = |code, down| TranslatedKey::HidKey { code, down };

        // Command+F4 is Alt+F4, and Command's release raises the Alt that went down.
        let command =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, true, false);
        assert_eq!(command.key, hid(0xE2, true));
        let f4 = translator.translate_key_stateful(SDL_SCANCODE_F4, SDL_KMOD_LGUI, true, false);
        assert_eq!(f4.key, hid(0x3D, true));
        let up = translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_NONE, false, false);
        assert_eq!(up.key, hid(0xE2, false));
        let _ = translator.translate_key_stateful(SDL_SCANCODE_F4, SDL_KMOD_NONE, false, false);
        assert!(translator.held_remote_keys().is_empty());

        // Smart routing sees the Windows key too: Option alone stays here, Option+E is Win+E.
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Smart);
        let option =
            translator.translate_key_stateful(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, false);
        assert_eq!(option.key, TranslatedKey::Ignored);
        let e = translator.translate_key_stateful(SDL_SCANCODE_E, SDL_KMOD_RALT, true, false);
        assert_eq!(
            (e.modifier_presses.as_slice(), e.key),
            (&[0xE7][..], hid(0x08, true))
        );

        // The way out is Ctrl+Option+Shift+R as printed on the keys, swapped or not.
        let mods = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;
        let release = translator.translate_key_stateful(SDL_SCANCODE_R, mods, true, false);
        assert_eq!(release.key, TranslatedKey::ReleaseInput);

        // Off, the keys go as they are.
        translator.set_swap_macos_modifiers(false);
        translator
            .shortcut_policy_mut()
            .set_mode(WorkShortcutMode::Remote);
        let plain =
            translator.translate_key_stateful(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, true, false);
        assert_eq!(plain.key, hid(0xE3, true));
    }

    #[test]
    fn the_numeric_pad_follows_num_lock() {
        let mut translator = WorkInputTranslator::new();
        let mut key = |scancode, modifiers, down| {
            translator
                .translate_key_stateful(scancode, modifiers, down, false)
                .key
        };
        let sent = |code, down| TranslatedKey::HidKey { code, down };
        let (on, off) = (SDL_KMOD_NUM, SDL_KMOD_NONE);
        assert_eq!(key(SDL_SCANCODE_KP_7, on, true), sent(0x5f, true));
        // Switched off while the key is down: the same key comes up.
        assert_eq!(key(SDL_SCANCODE_KP_7, off, false), sent(0x5f, false));
        if cfg!(target_os = "macos") {
            assert_eq!(key(SDL_SCANCODE_KP_7, off, true), sent(0x5f, true));
            return;
        }
        assert_eq!(key(SDL_SCANCODE_KP_7, off, true), sent(0x4a, true));
        assert_eq!(key(SDL_SCANCODE_KP_7, on, false), sent(0x4a, false));
        assert_eq!(key(SDL_SCANCODE_KP_PERIOD, off, true), sent(0x4c, true));
        assert_eq!(key(SDL_SCANCODE_KP_5, off, true), TranslatedKey::Ignored);
        assert_eq!(key(SDL_SCANCODE_KP_5, on, true), sent(0x5d, true));
        assert_eq!(key(SDL_SCANCODE_KP_PLUS, off, true), sent(0x57, true));
    }
}
