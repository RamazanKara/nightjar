//! Steam Controller (2026) protocol arrival mapping, SDL button/event synthesis, and HID
//! hardware probe/lizard-mode helpers.

use nightjar_policy::controller::pad_shortcut::Gate;
use nightjar_policy::sc26_hid::{
    self, AttributesBuilder, CMD_GET_ATTRIBUTES_VALUES, CMD_GET_DEVICE_INFO,
    CMD_GET_STRING_ATTRIBUTE, FEATURE_REPORT_SIZE, FEATURES_REPORT_ID, STRING_ATTR_BOARD_SERIAL,
    STRING_ATTR_UNIT_SERIAL, SUPPORTED_BUTTON_FLAGS,
};
use rubylight_protocol::steam_controller::{
    LEFT_PAD_CLICK_FLAG, LEFT_TRIGGER_CLICK_FLAG, LI_CCAP_GRIP_SENSE, LI_CCAP_SC26_BUTTONS,
    LI_CCAP_STEAM_ATTRIBUTES, LI_CCAP_STICK_TOUCH, LI_CTYPE_STEAM, RIGHT_PAD_CLICK_FLAG,
    RIGHT_TRIGGER_CLICK_FLAG,
};
use sdl3_sys::everything::*;

use crate::gamepad::pad::Guide;
use crate::gamepad_types::{BUTTON_MAP, arrival_capabilities_for, effective_connect_as};

use super::hid::HidDevice;

/// Resolves `(controller_type, arrival_capabilities, supported_button_flags)` for a physical
/// SC26 under stream-level `forced_ctype` (`0` = default `LI_CTYPE_STEAM`).
pub(crate) fn sc26_arrival_spec(forced_ctype: u8, motion: bool) -> (u8, u16, u32) {
    let kind = effective_connect_as(LI_CTYPE_STEAM, forced_ctype);
    let mut base = sc26_hid::arrival_capabilities(motion);
    if kind != LI_CTYPE_STEAM {
        base &= !(LI_CCAP_STEAM_ATTRIBUTES
            | LI_CCAP_GRIP_SENSE
            | LI_CCAP_STICK_TOUCH
            | LI_CCAP_SC26_BUTTONS);
    }
    let caps = arrival_capabilities_for(sc26_hid::scope_capabilities(kind, base), kind);
    let buttons = if kind == LI_CTYPE_STEAM {
        SUPPORTED_BUTTON_FLAGS
    } else {
        SUPPORTED_BUTTON_FLAGS
            & !(sc26_hid::TOUCH_ONLY_FLAGS
                | LEFT_PAD_CLICK_FLAG
                | RIGHT_PAD_CLICK_FLAG
                | LEFT_TRIGGER_CLICK_FLAG
                | RIGHT_TRIGGER_CLICK_FLAG)
    };
    (kind, caps, buttons)
}

/// Synthetic `SDL_JoystickID` base assigned to directly claimed physical SC26 devices for local
/// UI navigation (`App::navigate`, Control Center, Launch Curtain) and repeat tracking.
pub const SC26_JOYSTICK_ID_BASE: u32 = 0x5C26_0000;

/// Returns the synthetic `SDL_JoystickID` for a physical SC26 in controller slot `index`.
pub const fn sc26_joystick_id(index: u8) -> SDL_JoystickID {
    SDL_JoystickID(SC26_JOYSTICK_ID_BASE | (index as u32))
}

/// Converts Moonlight button flags into SDL `1 << SDL_GamepadButton` bitmask (`0..BUTTON_MAP.len()`).
pub(crate) fn moonlight_buttons_to_sdl_mask(buttons: u32) -> u32 {
    if buttons == 0 {
        return 0;
    }
    let mut sdl = 0u32;
    for (idx, &flag) in BUTTON_MAP.iter().enumerate() {
        if buttons & flag != 0 {
            sdl |= 1u32 << idx;
        }
    }
    sdl
}

/// Converts a single SDL button mask (`1 << SDL_GamepadButton`) back to its Moonlight button bit.
pub(crate) fn sdl_button_bit_to_moonlight(sdl_bit: u32) -> u32 {
    if sdl_bit == 0 {
        return 0;
    }
    let idx = sdl_bit.trailing_zeros() as usize;
    BUTTON_MAP.get(idx).copied().unwrap_or(0)
}

pub(super) fn trigger_u8_to_sdl_i16(v: u8) -> i16 {
    // Mapping::apply rounds down on the way back to 8 bits.
    (u32::from(v) * 32767).div_ceil(255) as i16
}

pub(super) fn synth_button_event(which: SDL_JoystickID, button: u8, down: bool) -> SDL_Event {
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.gbutton = SDL_GamepadButtonEvent {
        r#type: if down {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN
        } else {
            SDL_EVENT_GAMEPAD_BUTTON_UP
        },
        which,
        button,
        down,
        ..Default::default()
    };
    ev
}

pub(super) fn synth_axis_event(
    which: SDL_JoystickID,
    axis: SDL_GamepadAxis,
    value: i16,
) -> SDL_Event {
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.gaxis = SDL_GamepadAxisEvent {
        r#type: SDL_EVENT_GAMEPAD_AXIS_MOTION,
        which,
        axis: axis.0 as u8,
        value,
        ..Default::default()
    };
    ev
}

pub(crate) fn synth_removed_event(which: SDL_JoystickID) -> SDL_Event {
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.gdevice = SDL_GamepadDeviceEvent {
        r#type: SDL_EVENT_GAMEPAD_REMOVED,
        which,
        ..Default::default()
    };
    ev
}

/// Per-SC26 local chord state mirroring SDL `Pad`'s Guide-hold, Back-menu, and quit-combo fields.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sc26ChordState {
    /// Last report after local shortcuts and host capability filtering, for Single player.
    pub(crate) sent: crate::gamepad_types::Report,
    /// Physical SDL bit kept local until release, and the short tap replayed in Moonlight flags.
    pub(crate) radial_held: u32,
    pub(crate) radial_tap: Option<(u32, std::time::Instant)>,
    /// Last change while holding the wheel button, through its release report.
    pub(crate) radial_stick: Option<(f32, f32)>,
    pub(crate) raw_buttons: u32,
    pub(crate) prev_live_buttons: u32,
    pub(crate) back_waiting: bool,
    pub(crate) guide: Guide,
    pub(crate) guide_bit: u32,
    /// Follows Select for the combos that send a keyboard shortcut, as `Pad::shortcut_gate`.
    pub(crate) shortcut_gate: Option<Gate>,
    /// User-defined button combinations (`nightjar#471`), as `Pad::combo_gate`.
    pub(crate) combo_gate: Option<nightjar_policy::controller::pad_combo::Gate>,
    /// The triggers of the last live report, for a Select waiting in the gate.
    pub(crate) prev_triggers: (u8, u8),
}

impl Sc26ChordState {
    /// `buttons` (Moonlight flags) with what the gates hold back taken out and taps in.
    /// Injected combination targets are applied after `map_input` via [`Self::injected_buttons`].
    pub(crate) fn visible_buttons(&self, buttons: u32) -> u32 {
        let mut buttons = match &self.combo_gate {
            Some(gate) => {
                let held_sdl = moonlight_buttons_to_sdl_mask(buttons);
                let out = gate.output(
                    nightjar_policy::controller::pad_combo::sdl_mask_to_moonlight(held_sdl),
                );
                let wanted_sdl =
                    nightjar_policy::controller::pad_combo::moonlight_mask_to_sdl(out.physical);
                with_sdl_buttons(buttons, held_sdl, wanted_sdl)
            }
            None => buttons,
        };
        if let Some(gate) = &self.shortcut_gate {
            let held = moonlight_buttons_to_sdl_mask(buttons);
            buttons = with_sdl_buttons(buttons, held, gate.visible(held));
        }
        buttons
    }

    pub(crate) fn injected_buttons(&self) -> u32 {
        self.combo_gate.as_ref().map_or(0, |gate| {
            gate.output(
                nightjar_policy::controller::pad_combo::sdl_mask_to_moonlight(
                    self.prev_live_buttons,
                ),
            )
            .injected
        })
    }

    pub(crate) fn tick_combos(
        &mut self,
        combos: &[nightjar_policy::controller::pad_combo::Rule],
        now_ms: u64,
    ) -> bool {
        self.combo_gate
            .as_mut()
            .is_some_and(|gate| gate.tick(combos, now_ms))
    }

    pub(crate) fn tick_shortcuts(&mut self, now_ms: u64) -> bool {
        self.shortcut_gate
            .as_mut()
            .is_some_and(|gate| gate.tick(now_ms))
    }

    /// Releases any active button-combination target and hides currently held combo buttons.
    pub(crate) fn pause_combos(&mut self) {
        if let Some(gate) = &mut self.combo_gate {
            gate.off(
                nightjar_policy::controller::pad_combo::sdl_mask_to_moonlight(
                    self.prev_live_buttons,
                ),
            );
        }
    }

    /// The reports go on while the menu or the curtain has the controller: what a combo hid stays
    /// hidden until it is let go.
    pub(crate) fn pause_shortcuts(&mut self) {
        self.pause_combos();
        if let Some(gate) = &mut self.shortcut_gate {
            gate.off(self.prev_live_buttons);
        }
    }
}

/// `buttons` with its mapped buttons changed from `held` to `wanted`, both `1 << SDL_GamepadButton`;
/// the flags without an SDL button (grip and pad touches) stay.
pub(crate) fn with_sdl_buttons(buttons: u32, held: u32, wanted: u32) -> u32 {
    let flags = |mask: u32| {
        BUTTON_MAP
            .iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .fold(0, |flags, (_, flag)| flags | flag)
    };
    (buttons & !flags(held & !wanted)) | flags(wanted & !held)
}

fn query_feature_reply(
    dev: &mut dyn HidDevice,
    request: &[u8; FEATURE_REPORT_SIZE],
    expected_cmd: u8,
) -> Option<[u8; FEATURE_REPORT_SIZE]> {
    if dev.send_feature_report(request).is_err() {
        return None;
    }
    let mut reply = [0u8; FEATURE_REPORT_SIZE];
    for _ in 0..3 {
        reply.fill(0);
        reply[0] = FEATURES_REPORT_ID;
        if let Ok(n) = dev.get_feature_report(&mut reply)
            && n >= 3
            && reply[0] == FEATURES_REPORT_ID
            && reply[1] == expected_cmd
        {
            return Some(reply);
        }
    }
    None
}

/// Initializes a freshly opened SC26 HID handle (disabling lizard mode while keeping the firmware
/// Steam watchdog enabled) and queries firmware attributes (`0x83`, `0xF2`, `0xAE`) for `0x5500_0008`.
pub(super) fn init_and_probe(dev: &mut dyn HidDevice, pid: u16) -> AttributesBuilder {
    let _ = dev.send_feature_report(&sc26_hid::build_clear_digital_mappings_request());
    let _ = dev.send_feature_report(&sc26_hid::build_link_settings_request(true, false));

    let mut builder = AttributesBuilder::for_pid(0, pid).unwrap_or_default();
    if let Some(reply) = query_feature_reply(
        dev,
        &sc26_hid::build_get_attributes_request(),
        CMD_GET_ATTRIBUTES_VALUES,
    ) {
        builder.apply_attributes_reply(&reply);
    }
    if let Some(reply) = query_feature_reply(
        dev,
        &sc26_hid::build_get_device_info_request(0),
        CMD_GET_DEVICE_INFO,
    ) {
        builder.apply_device_info_reply(&reply);
    }
    for tag in [STRING_ATTR_UNIT_SERIAL, STRING_ATTR_BOARD_SERIAL] {
        if let Some(reply) = query_feature_reply(
            dev,
            &sc26_hid::build_get_string_attribute_request(tag),
            CMD_GET_STRING_ATTRIBUTE,
        ) {
            builder.apply_string_attribute_reply(&reply);
        }
    }
    builder
}

pub(super) fn restore_lizard_mode(dev: &mut dyn HidDevice) {
    // Stop rumble and restore default settings, digital mappings, keyboard/mouse lizard mode,
    // and the firmware watchdog when releasing any SC26 handle (USB, puck, or BLE) so the
    // controller keeps working on the desktop after Nightjar exits or releases it.
    let _ = dev.write_output(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let _ = dev.send_feature_report(&sc26_hid::build_load_default_settings_request());
    let _ = dev.send_feature_report(&sc26_hid::build_set_default_digital_mappings_request());
    let _ = dev.send_feature_report(&sc26_hid::build_link_settings_request(false, false));
}
