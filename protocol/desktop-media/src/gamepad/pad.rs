//! Individual SDL3 gamepad state, physical input reads, and Guide-hold tracking.

use crate::gamepad_types::{
    CTYPE_UNKNOWN, Mapping, PadSettings, Report, clickpad, drops_motion_and_touchpad_for,
};
use crate::pads_view::PadBrand;
use nightjar_core::input::packets::button;
use nightjar_policy::controller::pad_combo::{
    Rule as ComboRule, SdlGate as ComboGate, gate_ms, moonlight_mask_to_sdl,
};
use nightjar_policy::controller::pad_shortcut::{Combo, Gate, SDL, trigger_pulled};
use sdl3_sys::everything::*;

pub struct Pad {
    pub audio: Option<crate::controller_audio::Audio>,
    /// A DualSense on Bluetooth playing speaker and haptics PCM in its audio reports.
    pub bt_audio: Option<crate::dualsense_bt_audio::BtAudio>,
    pub id: SDL_JoystickID,
    pub handle: *mut SDL_Gamepad,
    /// Host controller slot: which controller this is, in the stream menu and the buttons page.
    /// A refused controller takes a free slot when another is unplugged ([`super::Gamepads::assign_slots`]).
    pub index: u8,
    /// The gamepad number the PC knows it as: `index`, or 0 for every controller with
    /// "Controllers" One player ([`crate::gamepad_types::sent_index`]).
    pub(super) sent_as: u8,
    /// Which one it is when it comes back, for the players' order.
    pub(super) who: nightjar_policy::controller::player_order::Who,
    pub key: String,
    pub name: String,
    pub mapping: Mapping,
    pub(super) raw_buttons: u32,
    /// Extra back-grip / right-pad-click buttons from Steam Deck hidraw (`DeckImu`), in SDL bits.
    pub(super) deck_extra_sdl: u32,
    pub(super) raw_axes: [i16; 6],
    /// The left and right trigger as Steam's menu, another window or Nightjar's menu left them.
    pub(super) triggers_elsewhere: [TriggerElsewhere; 2],
    /// USB vendor and product SDL reports (0 when it has none), sent as the controller's
    /// identity before its arrival. On SteamOS with `virtualgamepadinfo.txt`, Steam Virtual
    /// Gamepad reports the physical device's VID/PID here rather than `28de:11ff`.
    pub(super) usb_id: (u16, u16),
    /// True when SDL's underlying joystick GUID identifies this pad as Steam Input's virtual
    /// gamepad (`28de:11ff`), even when `virtualgamepadinfo.txt` rewrites `usb_id`.
    pub(super) steam_virtual: bool,
    #[cfg(target_os = "macos")]
    /// Apple's copy of a Steam Controller Puck ([`super::apple_puck`]).
    pub(super) apple_puck: bool,
    /// The Switch 2 controllers' C button (SDL's Misc 2) is down. It sits outside the button
    /// mapping and goes as `button::C`, which only a host that takes controller identities
    /// gets (its flag is a Steam Controller's left grip touch, nightjar#125).
    pub(super) c_down: bool,
    pub(super) mouse: crate::controller_mouse::Mouse,
    pub(super) touchpad: crate::controller_mouse::Touchpad,
    pub(super) buttons: u32,
    pub(super) lt: u8,
    pub(super) rt: u8,
    pub(super) ls: (i16, i16),
    pub(super) rs: (i16, i16),
    pub(super) announced: bool,
    /// This host has no gamepad slot for it ([`super::Gamepads::set_limit`]): it still drives the
    /// launcher and Nightjar's own menu, but its state, touch, motion and battery are not sent, nor
    /// a mouse or keyboard shortcut of it.
    pub(super) refused: bool,
    /// SDL reports a PlayStation pad or a touchpad click button: no Select+LB stand-in.
    pub(super) has_touchpad_click: bool,
    pub(super) clickpad_swallowed: u32,
    /// With Back opening the stream controls: Back is held while other buttons of a quit combo
    /// with Select are, so it counts toward that combo and opens the controls on release instead.
    pub(super) back_waiting: bool,
    /// Physical button bitmask SDL expects `set_motion` not to churn redundantly on repeated state.
    pub(super) motion_rates: [std::cell::Cell<u16>; 2],
    /// A game chose the light's colour ([`super::Gamepads::set_led`]).
    pub(super) game_light: std::cell::Cell<bool>,
    /// Holding Guide opens the stream menu: where this pad's Guide press is.
    pub(super) guide: Guide,
    /// The physical button (as `1 << SDL_GamepadButton`) `guide` follows: Guide, or Back with
    /// "Back button as Guide".
    pub(super) guide_bit: u32,
    /// The combos that send a keyboard shortcut follow Select here, from this controller's first
    /// button with one assigned. `raw_buttons` stays what is held; the PC sees the gate's share.
    pub(super) shortcut_gate: Option<Gate>,
    /// User-defined button combinations that hold a PC button (`nightjar#471`). None when empty.
    pub(super) combo_gate: Option<ComboGate>,
    /// Active physical controller touchpad contacts `(touchpad, finger)` sent to the host,
    /// cancelled on menu open, release or controller disconnect.
    pub(super) touchpad_contacts: Vec<(u8, u32)>,
    /// Direct read-only Steam Deck hidraw IMU reader when SDL exposes no sensors on Game Mode pads.
    pub(super) deck_imu: Option<super::steam_deck_imu::DeckImu>,
    /// Latched when `SDL_RumbleGamepad` returns `false` despite SDL's static cap property so
    /// `rumble_support_map()` persistently reports unsupported until reconnect.
    pub(super) rumble_failed: bool,
    /// The motors in the triggers of a controller SDL reads through XInput, which has none.
    #[cfg(any(windows, test))]
    pub(super) trigger_motors: Option<super::trigger_motors::TriggerMotors>,
}

/// A Guide press while holding it opens the stream menu. The press is kept from the PC until it is
/// known to be short (then the PC gets a whole tap), part of a chord, or long (then it is the menu's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Guide {
    #[default]
    Up,
    /// Down since then, not sent yet.
    Held(std::time::Instant),
    /// A short press, sent to the PC as down at this time; it goes up after [`GUIDE_TAP`].
    Tapped(std::time::Instant),
    /// Down with another button: the PC has it like any button.
    Passed,
    /// Held long enough: it opened the menu, and its release is the menu's too.
    Opened,
}

/// Which shortcut combos the player has set, and whether the stream is currently taking them.
#[derive(Clone, Copy)]
pub(super) struct ShortcutRules {
    pub(super) assigned: u8,
    pub(super) here: bool,
}

/// Makes the gate when a combo is in use and there is none yet: `held` is what the PC has.
pub(super) fn watch(gate: &mut Option<Gate>, rules: ShortcutRules, held: u32) {
    if rules.assigned != 0 && gate.is_none() {
        *gate = Some(Gate::holding(&SDL, held));
    }
}

/// How long the PC sees a short Guide press held: long enough for games and the system to notice it
/// (moonlight-android's minimum is 25 ms).
pub(crate) const GUIDE_TAP: std::time::Duration = std::time::Duration::from_millis(50);

/// How far a stick or trigger is out before it counts as held: beyond what a worn one rests at, near
/// XInput's own dead zones (a quarter of a stick's way, 30 of a trigger's 255 steps).
const STICK_HELD: i32 = 8192;
const TRIGGER_HELD: i32 = 3855;

const TRIGGERS: [SDL_GamepadAxis; 2] = [
    SDL_GAMEPAD_AXIS_LEFT_TRIGGER,
    SDL_GAMEPAD_AXIS_RIGHT_TRIGGER,
];

/// SDL's trigger position in the PC's steps.
fn trigger_step(value: i16) -> u8 {
    (value.max(0) >> 7) as u8
}

/// A trigger pulled while the controllers were not the PC's: up for the PC until it is let go, like
/// a button whose press went elsewhere. Holds the lowest it has stood since.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TriggerElsewhere(Option<u8>);

impl TriggerElsewhere {
    /// Pulled no further, it is let go: XInput's own dead zone.
    const UP: u8 = 30;
    /// Pulled this much further than it stood, it is pulled anew. A worn trigger may rest beyond
    /// [`Self::UP`] and would never be let go.
    const PULL: u16 = 64;

    /// The controllers are the PC's again, or `value` went elsewhere.
    pub(crate) fn left_at(value: u8) -> Self {
        Self((value > Self::UP).then_some(value))
    }

    pub(crate) fn is_held(self) -> bool {
        self.0.is_some()
    }

    /// Whether the trigger's next `value` is the PC's.
    pub(crate) fn passes(&mut self, value: u8) -> bool {
        let Some(low) = self.0 else {
            return true;
        };
        let passes = value <= Self::UP || u16::from(value) >= u16::from(low) + Self::PULL;
        self.0 = (!passes).then_some(low.min(value));
        passes
    }
}

/// Whether a controller in this physical state is in use though it sends nothing new: a button down,
/// a stick or trigger held out.
fn held(any_button: bool, axes: [i16; 6]) -> bool {
    let out = |axis: i16, from: i32| i32::from(axis).abs() > from;
    any_button
        || axes[..4].iter().any(|axis| out(*axis, STICK_HELD))
        || axes[4..].iter().any(|axis| out(*axis, TRIGGER_HELD))
}

impl super::Gamepads {
    /// Whether the player holds any controller as it is, the Steam Controllers read without SDL
    /// included.
    pub fn in_hand(&self) -> bool {
        self.held() || self.sc26.held()
    }

    /// The triggers held now were not pulled for the PC: Steam's menu or another window takes the
    /// controllers, or Nightjar's menu gives them back (`nightjar#471`). Letting a button go sends
    /// nothing then, but a trigger tells its position with every change.
    pub fn leave_out_triggers(&mut self) {
        for pad in &mut self.pads {
            pad.triggers_elsewhere = TRIGGERS.map(|axis| {
                // SAFETY: an open gamepad handle on the UI thread; a null one reads as 0.
                let value = unsafe { SDL_GetGamepadAxis(pad.handle, axis) };
                TriggerElsewhere::left_at(trigger_step(value))
            });
        }
    }

    /// `event` went to Steam's menu or another window, and with it how far a trigger is pulled.
    pub fn went_elsewhere(&mut self, event: &SDL_Event) {
        // SAFETY: union members read by event type.
        let axis = unsafe {
            if SDL_EventType(event.r#type) != SDL_EVENT_GAMEPAD_AXIS_MOTION {
                return;
            }
            event.gaxis
        };
        if let Some(trigger) = trigger_index(axis.axis)
            && let Some(pad) = self.find(axis.which)
        {
            pad.triggers_elsewhere[trigger] = TriggerElsewhere::left_at(trigger_step(axis.value));
        }
    }

    /// Once per pass, before [`Self::poll_sc26_with_local_actions`]: whether Steam, another window
    /// or Nightjar's menu has the controllers. Sticks count from where they stand afterwards.
    pub fn note_sc26_away(&mut self, away: bool) {
        self.sc26_away |= away;
    }

    /// Whether any controller is held as it is ([`held`]), so its next change is read at the pace of
    /// one in use. The mapping does not matter: the read finds the change before it is mapped.
    pub fn held(&self) -> bool {
        self.pads.iter().any(|pad| {
            // SAFETY: open gamepad handles on the UI thread; a null one reads as nothing pressed.
            unsafe {
                let button = (0..SDL_GAMEPAD_BUTTON_COUNT.0)
                    .any(|i| SDL_GetGamepadButton(pad.handle, SDL_GamepadButton(i)));
                let axes = std::array::from_fn(|i| {
                    SDL_GetGamepadAxis(pad.handle, SDL_GamepadAxis(i as i32))
                });
                held(button, axes)
            }
        })
    }
}

/// Whether `axis` is a trigger and was pulled between two of its values, for a waiting Select.
pub(super) fn pulls_trigger(axis: u8, before: i16, now: i16) -> bool {
    trigger_index(axis).is_some() && trigger_pulled(trigger_step(before), trigger_step(now))
}

/// The place of `axis` in [`TRIGGERS`].
fn trigger_index(axis: u8) -> Option<usize> {
    TRIGGERS.iter().position(|t| t.0 == i32::from(axis))
}

impl Pad {
    /// `value` of `axis` as the stream takes it ([`Self::triggers_elsewhere`]).
    pub(super) fn trigger_here(&mut self, axis: u8, value: i16) -> i16 {
        match trigger_index(axis) {
            Some(i) if !self.triggers_elsewhere[i].passes(trigger_step(value)) => 0,
            _ => value,
        }
    }

    /// Combined raw physical SDL button mask including Steam Deck hidraw extra grips while a
    /// button-combination gate is active (never mixed into `pad.buttons` when no combos are saved).
    pub(super) fn raw_all_buttons(&self) -> u32 {
        if self.combo_gate.is_some() {
            self.raw_buttons | self.deck_extra_sdl
        } else {
            self.raw_buttons
        }
    }

    /// Physical `(buttons, axes)` as SDL reports them right now (must run on the UI thread),
    /// including Steam Deck hidraw back grips when attached.
    pub fn raw_physical(&self) -> (u32, [i16; 6]) {
        // Read physical state so the test view works without sending input to a PC.
        let extra = self
            .deck_imu
            .as_ref()
            .map_or(0, |imu| moonlight_mask_to_sdl(imu.extra_buttons()));
        unsafe {
            let buttons = (0..21)
                .filter(|i| SDL_GetGamepadButton(self.handle, SDL_GamepadButton(*i)))
                .fold(extra, |bits, i| bits | (1 << i));
            let axes =
                std::array::from_fn(|i| SDL_GetGamepadAxis(self.handle, SDL_GamepadAxis(i as i32)));
            (buttons, axes)
        }
    }

    pub fn brand(&self) -> PadBrand {
        // SAFETY: an open gamepad handle on the UI thread.
        match unsafe { SDL_GetGamepadType(self.handle) } {
            SDL_GAMEPAD_TYPE_PS3 | SDL_GAMEPAD_TYPE_PS4 | SDL_GAMEPAD_TYPE_PS5 => {
                PadBrand::PlayStation
            }
            SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO
            | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT
            | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT
            | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR => PadBrand::Nintendo,
            _ => PadBrand::Xbox,
        }
    }

    /// Whether SDL reports standard gamepad rumble motor support for this controller and no
    /// prior hardware rumble command has failed on it.
    pub fn rumble_supported(&self) -> bool {
        if self.handle.is_null() || self.rumble_failed {
            return false;
        }
        // SAFETY: an open gamepad handle on the UI thread.
        unsafe {
            let props = SDL_GetGamepadProperties(self.handle);
            props != 0 && SDL_GetBooleanProperty(props, SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN, false)
        }
    }

    /// The physical state through `mapping` and `settings` (the stream's [`PadSettings`], from the
    /// settings, or the face button swap alone), for the buttons page's test view.
    pub fn preview(&self, mapping: &Mapping, settings: impl Into<PadSettings>) -> Report {
        let (buttons, axes) = self.raw_physical();
        mapping.apply(buttons, axes, settings.into())
    }

    /// The gamepad number the PC knows this controller as, or None when the host has no slot
    /// for it ([`super::Gamepads::set_limit`]).
    pub fn slot(&self) -> Option<u8> {
        (!self.refused).then_some(self.sent_as)
    }

    pub(super) fn update_with(&mut self, settings: PadSettings, forced_ctype: u8) {
        let (mut visible, injected) = self.combo_visible_sdl(self.raw_all_buttons());
        if let Some(gate) = &self.shortcut_gate {
            visible = gate.visible(visible);
        }
        self.update_from_injected(visible, injected, settings, forced_ctype);
    }

    /// Physical SDL buttons that pass through the button-combination gate, plus injected wire flags.
    pub(super) fn combo_visible_sdl(&self, held_sdl: u32) -> (u32, u32) {
        match &self.combo_gate {
            Some(gate) => gate.visible_sdl(held_sdl),
            None => (held_sdl, 0),
        }
    }

    /// Advances the button-combination gate; returns any leading `(physical_sdl, injected_ml)`
    /// report to send before the current one.
    pub(super) fn step_combos(
        &mut self,
        held_sdl: u32,
        combos: &[ComboRule],
        here: bool,
        now: std::time::Instant,
    ) -> Option<(u32, u32)> {
        let here = here && !self.mouse.active && !self.refused;
        self.combo_gate
            .as_mut()?
            .step_sdl(held_sdl, combos, here, now)
    }

    /// Settles a pending button combination before a trigger pull or extra button.
    pub(super) fn pass_combos_on(
        &mut self,
        combos: &[ComboRule],
        here: bool,
        now: std::time::Instant,
    ) -> bool {
        let here = here && !self.mouse.active && !self.refused;
        let raw = self.raw_all_buttons();
        match &mut self.combo_gate {
            Some(gate) if here => gate.pass_on(combos, true, now),
            Some(gate) => {
                gate.off_sdl(raw);
                false
            }
            None => false,
        }
    }

    /// Tells the gate which buttons are held now. The combo that fired, and the buttons to send
    /// before the current ones ([`Self::update_from`]).
    pub(super) fn step_shortcuts(
        &mut self,
        held: u32,
        rules: ShortcutRules,
        now: std::time::Instant,
    ) -> (Option<Combo>, Option<u32>) {
        let here = rules.here && !self.mouse.active && !self.refused;
        let Some(gate) = &mut self.shortcut_gate else {
            return (None, None);
        };
        if !here {
            gate.off(held);
            return (None, None);
        }
        let step = gate.step(held, rules.assigned, gate_ms(now));
        (step.fired, step.before)
    }

    /// Something the gate has no button for is pressed: true when a waiting Select has to be sent
    /// before it.
    pub(super) fn pass_select_on(&mut self, rules: ShortcutRules, now: std::time::Instant) -> bool {
        let here = rules.here && !self.mouse.active && !self.refused;
        match &mut self.shortcut_gate {
            Some(gate) if here => gate.pass_on(gate_ms(now)),
            Some(gate) => {
                gate.off(self.raw_buttons);
                false
            }
            None => false,
        }
    }

    /// The controller's state for the PC with `raw_buttons` held and `injected` target wire flags.
    pub(super) fn update_from_injected(
        &mut self,
        raw_buttons: u32,
        injected: u32,
        settings: PadSettings,
        forced_ctype: u8,
    ) {
        let state = self.mapping.apply(raw_buttons, self.raw_axes, settings);
        let effective = self.mapping.effective_connect_as(forced_ctype);
        self.buttons = (if self
            .mapping
            .emulates_clickpad_for(self.has_touchpad_click, effective)
        {
            clickpad(state.buttons, &mut self.clickpad_swallowed)
        } else {
            state.buttons
        }) | injected
            | if self.c_down { button::C } else { 0 };
        self.lt = state.lt;
        self.rt = state.rt;
        self.ls = state.ls;
        self.rs = state.rs;
    }

    pub fn supports_audio(&self) -> bool {
        unsafe {
            SDL_GetGamepadType(self.handle) == SDL_GAMEPAD_TYPE_PS5
                && SDL_GetGamepadConnectionState(self.handle) == SDL_JOYSTICK_CONNECTION_WIRED
        }
    }

    /// A DualSense on Bluetooth, which plays speaker and haptics PCM through Sony's Bluetooth
    /// audio reports (on Windows, Linux and macOS).
    pub fn supports_bt_audio(&self) -> bool {
        // SAFETY: `self.handle` is an open `SDL_Gamepad` on the UI thread.
        unsafe {
            if SDL_GetGamepadType(self.handle) != SDL_GAMEPAD_TYPE_PS5 {
                return false;
            }
            let connection = SDL_GetGamepadConnectionState(self.handle);
            let has_hid_path = !SDL_GetGamepadPath(self.handle).is_null();
            crate::dualsense_bt_audio::supports_bt_audio_connection(
                std::env::consts::OS,
                connection,
                has_hid_path,
            )
        }
    }

    /// Whether the controller plays the stream's speaker and haptics PCM, over USB audio or
    /// Bluetooth reports.
    pub fn plays_pcm(&self) -> bool {
        self.audio.is_some() || self.bt_audio.as_ref().is_some_and(|bt| bt.alive())
    }

    pub(super) fn report(&self) -> Report {
        // When combo_gate is active, Steam Deck hidraw grips are already merged into `self.buttons`
        // through `self.deck_extra_sdl` -> `combo_gate` -> `mapping`, so never OR them raw again.
        let deck_extra = if self.combo_gate.is_some() {
            0
        } else {
            self.deck_imu.as_ref().map_or(0, |imu| imu.extra_buttons())
        };
        self.report_with_extra(deck_extra)
    }

    pub(super) fn report_with_extra(&self, deck_extra: u32) -> Report {
        // The Deck reader supplies Moonlight flags after Steam's duplicate grips are removed.
        // Map only those extra presses. SDL's buttons have already been mapped.
        let extra = if deck_extra == 0 {
            0
        } else {
            let raw = crate::steam_controller_2026::moonlight_buttons_to_sdl_mask(deck_extra);
            self.mapping.map_buttons(raw, false)
        };
        Report {
            buttons: self.buttons | extra,
            lt: self.lt,
            rt: self.rt,
            ls: self.ls,
            rs: self.rs,
        }
    }

    /// Whether this controller is Steam Input's virtual gamepad (`28de:11ff`), including when
    /// `virtualgamepadinfo.txt` rewrites [`Self::usb_id`] to the physical controller's VID/PID.
    pub(super) fn is_steam_virtual(&self) -> bool {
        self.steam_virtual || super::is_steam_virtual_gamepad(self.usb_id.0, self.usb_id.1)
    }

    pub(super) fn has_deck_imu(&self) -> bool {
        self.deck_imu.is_some()
    }

    pub(super) fn has_sdl_sensors(&self) -> bool {
        // SAFETY: `self.handle` is an open `SDL_Gamepad` owned by `Pad`.
        !self.handle.is_null()
            && unsafe {
                SDL_GamepadHasSensor(self.handle, SDL_SENSOR_ACCEL)
                    || SDL_GamepadHasSensor(self.handle, SDL_SENSOR_GYRO)
            }
    }

    /// Whether this controller advertises and emits SDL gyro/accelerometer motion to the host.
    /// Native SDL sensors (including physical Steam Deck `28de:1205`) expose motion whenever not
    /// explicitly pinned to Xbox; Game Mode's virtual pad (`28de:11ff`, no SDL sensors) keeps its
    /// Xbox fallback on arrival under `Automatic` (`#221`) and advertises motion proactively only
    /// when pinned to PlayStation, Nintendo, or Steam Controller.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn exposes_motion(&self) -> bool {
        self.exposes_motion_for(CTYPE_UNKNOWN)
    }

    pub(super) fn exposes_motion_for(&self, forced_ctype: u8) -> bool {
        let connect_as = self.mapping.effective_connect_as(forced_ctype);
        if self.has_sdl_sensors() {
            !drops_motion_and_touchpad_for(connect_as)
        } else if super::steam_deck_imu::is_steam_deck_pad(self.usb_id, &self.name)
            || self.has_deck_imu()
        {
            super::steam_deck_imu::wants_steam_deck_motion(connect_as)
        } else {
            !drops_motion_and_touchpad_for(connect_as)
        }
    }

    /// Whether this controller accepts an explicit host `SetMotionEventState` request. Unlike
    /// [`Self::exposes_motion`] (arrival advertisement), an explicit host motion request under
    /// `Automatic` activates the Game Mode Steam Deck hidraw reader once the host attaches a
    /// virtual Steam Deck (`usbip-win2`).
    pub(super) fn accepts_motion_request_for(&self, forced_ctype: u8) -> bool {
        !drops_motion_and_touchpad_for(self.mapping.effective_connect_as(forced_ctype))
    }

    pub(super) fn cancel_touchpad_contacts_for(
        &mut self,
        forced_ctype: u8,
        queue: &mut nightjar_core::input::InputQueue,
    ) {
        if let Some(deck_imu) = &self.deck_imu {
            deck_imu.cancel_touches(queue);
        }
        let drop_touch =
            drops_motion_and_touchpad_for(self.mapping.effective_connect_as(forced_ctype));
        for (touchpad, finger) in self.touchpad_contacts.drain(..) {
            if !self.refused && !drop_touch {
                let _ = queue.send_controller_touch(
                    self.sent_as,
                    nightjar_core::input::packets::touch_event::CANCEL,
                    touchpad,
                    finger,
                    0.0,
                    0.0,
                    0.0,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deck_grips_and_touchpad_follow_the_mapping_once() {
        let mut pads = super::super::Gamepads::default();
        pads.push_test_mouse_pad((0, 0), (0, 0));
        let pad = &mut pads.pads[0];
        let held = button::PADDLE1 | button::PADDLE2 | button::TOUCHPAD;
        assert_eq!(pad.report_with_extra(held).buttons, held);

        pad.mapping.buttons[SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1.0 as usize] = Some(button::A);
        pad.mapping.buttons[SDL_GAMEPAD_BUTTON_LEFT_PADDLE1.0 as usize] = Some(0);
        pad.mapping.buttons[SDL_GAMEPAD_BUTTON_TOUCHPAD.0 as usize] = Some(button::B);
        pad.mapping.buttons[SDL_GAMEPAD_BUTTON_SOUTH.0 as usize] = Some(button::Y);
        pad.buttons = button::PADDLE2;
        assert_eq!(
            pad.report_with_extra(held).buttons,
            button::PADDLE2 | button::A | button::B
        );
        assert_eq!(pad.report_with_extra(0).buttons, button::PADDLE2);
    }

    #[test]
    fn a_held_button_stick_or_trigger_counts_and_a_worn_stick_at_rest_does_not() {
        assert!(!held(false, [0; 6]), "at rest");
        assert!(held(true, [0; 6]), "a button down");
        for axis in 0..4 {
            for out in [i16::MIN, -9000, 9000, i16::MAX] {
                let mut axes = [0; 6];
                axes[axis] = out;
                assert!(held(false, axes), "stick axis {axis} at {out}");
            }
        }
        for axis in 4..6 {
            let mut axes = [0; 6];
            axes[axis] = 4000;
            assert!(held(false, axes), "trigger {axis}, eighth of its way");
        }
        // A worn stick rests up to about a fifth out, a worn trigger a few steps in: with those a
        // controller lying on the table would be read every millisecond for good.
        assert!(!held(false, [6500, -6500, 6500, -6500, 1500, 1500]));
        assert!(!super::super::Gamepads::default().held(), "no controller");
    }
}
