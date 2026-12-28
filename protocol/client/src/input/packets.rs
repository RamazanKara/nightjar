//! Input packet layouts (`Input.h`). Every packet starts with its length after the length
//! field (big-endian) and a little-endian magic; the fields that follow are little-endian
//! except mouse motion and scroll, which are big-endian.

use crate::control::wire::{channel, Delivery};

pub use rubylight_wire::input::magic;

/// Laptop touchpad packets (`SS_TOUCHPAD_*`): x and y are on the touchpad's own surface, 0-1.
pub mod touchpad {
    /// `LI_TOUCHPAD_BUTTON_PRIMARY`: the touchpad's click is down.
    pub const BUTTON_PRIMARY: u8 = 0x01;
    /// Contacts in one frame packet.
    pub const MAX_FRAME_CONTACTS: usize = rubylight_wire::input::MAX_CONTACTS;
    /// `LI_ROT_UNKNOWN`.
    pub const ROTATION_UNKNOWN: u16 = 0xFFFF;
}

/// One contact of a touchpad frame packet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchpadContact {
    pub event: u8,
    pub pointer_id: u32,
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

/// moonlight-common-c's `normalizedFloatToUint16`.
fn unit_u16(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

/// `LI_TOUCH_EVENT_*`, for touch, pen and controller touch events.
pub mod touch_event {
    pub const HOVER: u8 = 0x00;
    pub const DOWN: u8 = 0x01;
    pub const UP: u8 = 0x02;
    pub const MOVE: u8 = 0x03;
    pub const CANCEL: u8 = 0x04;
    pub const BUTTON_ONLY: u8 = 0x05;
    pub const HOVER_LEAVE: u8 = 0x06;
    pub const CANCEL_ALL: u8 = 0x07;

    /// Hover and move events may be dropped for a newer one.
    pub fn is_batchable(event: u8) -> bool {
        event == HOVER || event == MOVE
    }

    /// A contact, or all of them, went away.
    pub fn is_end(event: u8) -> bool {
        matches!(event, UP | CANCEL | HOVER_LEAVE | CANCEL_ALL)
    }
}

/// `LI_MOTION_TYPE_*`.
pub mod motion_type {
    pub const ACCEL: u8 = 0x01;
    pub const GYRO: u8 = 0x02;
}

/// `MODIFIER_*` for keyboard events.
pub mod modifier {
    pub const SHIFT: u8 = 0x01;
    pub const CTRL: u8 = 0x02;
    pub const ALT: u8 = 0x04;
    pub const META: u8 = 0x08;
    /// An extended key (0xE0 scancode prefix); a Sunshine extension.
    pub const EXTENDED: u8 = 0x10;
}

/// The keypad's Enter as `InputQueue::send_keyboard` takes it and a client remembers it while
/// held: `VK_RETURN` with a bit above the virtual keys, so its release never lets go of the
/// ordinary Enter. On the wire it is `VK_RETURN` with [`modifier::EXTENDED`].
pub const KEYPAD_ENTER: u16 = 0x10D;

/// `BUTTON_*` mouse buttons.
pub mod mouse_button {
    pub const LEFT: u8 = 0x01;
    pub const MIDDLE: u8 = 0x02;
    pub const RIGHT: u8 = 0x03;
    pub const X1: u8 = 0x04;
    pub const X2: u8 = 0x05;
}

pub use nightjar_policy::gamepad_constants::{button, capability};

/// Most controllers (bits in the active gamepad mask).
pub const MAX_CONTROLLERS: u8 = 16;

/// One input event, as encoded on the wire.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// Tells GFE to send rumble; sent once when input starts.
    EnableHaptics,
    Keyboard {
        key_code: u16,
        down: bool,
        modifiers: u8,
        flags: u8,
    },
    /// UTF-8 text; the queue sends one code point per packet.
    Text(Vec<u8>),
    MouseMove {
        dx: i16,
        dy: i16,
    },
    /// `width` and `height` are as sent: the queue subtracts one from the reference size.
    MousePosition {
        x: i16,
        y: i16,
        width: i16,
        height: i16,
    },
    MouseButton {
        button: u8,
        down: bool,
    },
    Scroll {
        amount: i16,
    },
    HScroll {
        amount: i16,
    },
    Controller {
        number: u16,
        active_mask: u16,
        buttons: u32,
        left_trigger: u8,
        right_trigger: u8,
        left_stick: (i16, i16),
        right_stick: (i16, i16),
    },
    ControllerArrival {
        number: u8,
        kind: u8,
        capabilities: u16,
        supported_buttons: u32,
    },
    /// The controller's USB vendor and product, sent before its arrival.
    ControllerIdentity {
        number: u8,
        vendor: u16,
        product: u16,
    },
    /// Nonary's 20-byte speaker binding (`rubylight_protocol::ps_speaker_pcm::Binding`), sent
    /// just before a PlayStation controller's arrival on a stream with speaker PCM.
    SpeakerBinding {
        number: u8,
        owner: u64,
    },
    /// Physical Steam Controller (2026) firmware attributes (`0x5500_0008`), sent before its
    /// `LI_CTYPE_STEAM` arrival so the host's virtual Steam Controller matches hardware.
    SteamAttributes(rubylight_protocol::steam_controller::SteamAttributes),
    Touch {
        event: u8,
        pointer_id: u32,
        x: f32,
        y: f32,
        pressure_or_distance: f32,
        contact_major: f32,
        contact_minor: f32,
        rotation: u16,
    },
    Pen {
        event: u8,
        tool: u8,
        buttons: u8,
        x: f32,
        y: f32,
        pressure_or_distance: f32,
        contact_major: f32,
        contact_minor: f32,
        rotation: u16,
        tilt: u8,
        /// Barrel roll, degrees 0-359 clockwise; a known one makes this 0x5500000B, and
        /// `rubylight_protocol::pen::ROLL_UNKNOWN` keeps the stock 0x55000003.
        roll: u16,
    },
    ControllerTouch {
        number: u8,
        event: u8,
        touchpad: u8,
        pointer_id: u32,
        x: f32,
        y: f32,
        pressure: f32,
    },
    ControllerMotion {
        number: u8,
        motion_type: u8,
        x: f32,
        y: f32,
        z: f32,
    },
    ControllerBattery {
        number: u8,
        state: u8,
        percentage: u8,
    },
    /// One laptop touchpad contact (`LiSendTouchpadEvent`).
    Touchpad {
        event: u8,
        buttons: u8,
        rotation: u16,
        pointer_id: u32,
        width_mm: u16,
        height_mm: u16,
        x: f32,
        y: f32,
        pressure: f32,
        contact_major: f32,
        contact_minor: f32,
    },
    /// The contacts of one laptop touchpad frame (`LiSendTouchpadFrameEvent`); `count` of
    /// `contacts` are used, the rest go as zeros.
    TouchpadFrame {
        count: u8,
        buttons: u8,
        rotation: u16,
        width_mm: u16,
        height_mm: u16,
        contacts: [TouchpadContact; touchpad::MAX_FRAME_CONTACTS],
    },
}

impl InputEvent {
    pub fn magic(&self) -> u32 {
        match self {
            Self::EnableHaptics => magic::ENABLE_HAPTICS,
            Self::Keyboard { down: true, .. } => magic::KEY_DOWN,
            Self::Keyboard { down: false, .. } => magic::KEY_UP,
            Self::Text(_) => magic::UTF8_TEXT,
            Self::MouseMove { .. } => magic::MOUSE_MOVE_REL,
            Self::MousePosition { .. } => magic::MOUSE_MOVE_ABS,
            Self::MouseButton { down: true, .. } => magic::MOUSE_BUTTON_DOWN,
            Self::MouseButton { down: false, .. } => magic::MOUSE_BUTTON_UP,
            Self::Scroll { .. } => magic::SCROLL,
            Self::HScroll { .. } => magic::HSCROLL,
            Self::Controller { .. } => magic::MULTI_CONTROLLER,
            Self::ControllerArrival { .. } => magic::CONTROLLER_ARRIVAL,
            Self::ControllerIdentity { .. } => magic::CONTROLLER_IDENTITY,
            Self::SpeakerBinding { .. } => rubylight_protocol::ps_speaker_pcm::BINDING_MAGIC,
            Self::SteamAttributes(_) => magic::STEAM_ATTRIBUTES,
            Self::Touch { .. } => magic::TOUCH,
            Self::Pen {
                roll: rubylight_protocol::pen::ROLL_UNKNOWN,
                ..
            } => magic::PEN,
            Self::Pen { .. } => magic::PEN_BARREL_ROLL,
            Self::ControllerTouch { .. } => magic::CONTROLLER_TOUCH,
            Self::ControllerMotion { .. } => magic::CONTROLLER_MOTION,
            Self::ControllerBattery { .. } => magic::CONTROLLER_BATTERY,
            Self::Touchpad { .. } => magic::TOUCHPAD,
            Self::TouchpadFrame { .. } => magic::TOUCHPAD_FRAME,
        }
    }

    /// The packet as the host parses it. `sunshine` carries the upper controller button
    /// flags, which GFE does not take.
    pub fn encode(&self, sunshine: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        self.encode_into(sunshine, &mut out);
        out
    }

    /// Encodes the packet into `out` (replacing its contents), avoiding a per-event allocation
    /// for callers that reuse a buffer.
    pub fn encode_into(&self, sunshine: bool, out: &mut Vec<u8>) {
        out.clear();
        self.append_encoded(sunshine, out);
    }

    /// Appends the encoded packet to `out`, letting callers batch multiple encoded packets into
    /// one reusable flat buffer with zero per-packet heap allocations.
    pub(crate) fn append_encoded(&self, sunshine: bool, out: &mut Vec<u8>) {
        let start = out.len();
        out.reserve(64);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&self.magic().to_le_bytes());
        let le16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_le_bytes());
        let be16 = |out: &mut Vec<u8>, v: i16| out.extend_from_slice(&v.to_be_bytes());
        let float = |out: &mut Vec<u8>, v: f32| out.extend_from_slice(&v.to_le_bytes());
        match *self {
            Self::EnableHaptics => le16(out, 1),
            Self::Keyboard {
                key_code,
                modifiers,
                flags,
                ..
            } => {
                out.push(flags);
                le16(out, key_code);
                out.push(modifiers);
                le16(out, 0);
            }
            Self::Text(ref text) => out.extend_from_slice(text),
            Self::MouseMove { dx, dy } => {
                be16(out, dx);
                be16(out, dy);
            }
            Self::MousePosition {
                x,
                y,
                width,
                height,
            } => {
                be16(out, x);
                be16(out, y);
                be16(out, 0);
                be16(out, width);
                be16(out, height);
            }
            Self::MouseButton { button, .. } => out.push(button),
            Self::Scroll { amount } => {
                be16(out, amount);
                be16(out, amount);
                be16(out, 0);
            }
            Self::HScroll { amount } => be16(out, amount),
            Self::Controller {
                number,
                active_mask,
                buttons,
                left_trigger,
                right_trigger,
                left_stick,
                right_stick,
            } => {
                le16(out, 0x001A);
                le16(out, number);
                le16(out, active_mask);
                le16(out, 0x0014);
                le16(out, buttons as u16);
                out.push(left_trigger);
                out.push(right_trigger);
                for axis in [left_stick.0, left_stick.1, right_stick.0, right_stick.1] {
                    le16(out, axis as u16);
                }
                le16(out, 0x009C);
                le16(out, if sunshine { (buttons >> 16) as u16 } else { 0 });
                le16(out, 0x0055);
            }
            Self::ControllerArrival {
                number,
                kind,
                capabilities,
                supported_buttons,
            } => {
                out.push(number);
                out.push(kind);
                le16(out, capabilities);
                out.extend_from_slice(&supported_buttons.to_le_bytes());
            }
            Self::ControllerIdentity {
                number,
                vendor,
                product,
            } => {
                // `ControllerIdentity::encode`: controller, reserved, vendor, product, reserved.
                out.extend_from_slice(&[number, 0]);
                le16(out, vendor);
                le16(out, product);
                out.extend_from_slice(&[0, 0]);
            }
            // `Binding::encode`: slot, version 1, owner.
            Self::SpeakerBinding { number, owner } => {
                le16(out, u16::from(number));
                le16(out, rubylight_protocol::ps_speaker_pcm::BINDING_VERSION);
                out.extend_from_slice(&owner.to_le_bytes());
            }
            Self::SteamAttributes(attributes) => {
                out.truncate(start);
                out.extend_from_slice(&attributes.encode());
                return;
            }
            Self::Touch {
                event,
                pointer_id,
                x,
                y,
                pressure_or_distance,
                contact_major,
                contact_minor,
                rotation,
            } => {
                out.push(event);
                out.push(0);
                le16(out, rotation);
                out.extend_from_slice(&pointer_id.to_le_bytes());
                for v in [x, y, pressure_or_distance, contact_major, contact_minor] {
                    float(out, v);
                }
            }
            Self::Pen {
                event,
                tool,
                buttons,
                x,
                y,
                pressure_or_distance,
                contact_major,
                contact_minor,
                rotation,
                tilt,
                roll,
            } => {
                out.extend_from_slice(&[event, tool, buttons, 0]);
                for v in [x, y, pressure_or_distance] {
                    float(out, v);
                }
                le16(out, rotation);
                out.extend_from_slice(&[tilt, 0]);
                float(out, contact_major);
                float(out, contact_minor);
                if roll != rubylight_protocol::pen::ROLL_UNKNOWN {
                    le16(out, roll);
                    le16(out, 0);
                }
            }
            Self::ControllerTouch {
                number,
                event,
                touchpad,
                pointer_id,
                x,
                y,
                pressure,
            } => {
                out.extend_from_slice(&[number, event, 0, touchpad]);
                out.extend_from_slice(&pointer_id.to_le_bytes());
                for v in [x, y, pressure] {
                    float(out, v);
                }
            }
            Self::ControllerMotion {
                number,
                motion_type,
                x,
                y,
                z,
            } => {
                out.extend_from_slice(&[number, motion_type, 0, 0]);
                for v in [x, y, z] {
                    float(out, v);
                }
            }
            Self::ControllerBattery {
                number,
                state,
                percentage,
            } => {
                out.extend_from_slice(&[number, state, percentage, 0]);
            }
            Self::Touchpad {
                event,
                buttons,
                rotation,
                pointer_id,
                width_mm,
                height_mm,
                x,
                y,
                pressure,
                contact_major,
                contact_minor,
            } => {
                out.extend_from_slice(&[event, buttons]);
                le16(out, rotation);
                out.extend_from_slice(&pointer_id.to_le_bytes());
                le16(out, width_mm);
                le16(out, height_mm);
                for v in [x, y, pressure, contact_major, contact_minor] {
                    float(out, v);
                }
            }
            Self::TouchpadFrame {
                count,
                buttons,
                rotation,
                width_mm,
                height_mm,
                contacts,
            } => {
                out.extend_from_slice(&[count, buttons]);
                le16(out, rotation);
                le16(out, width_mm);
                le16(out, height_mm);
                for (i, c) in contacts.iter().enumerate() {
                    let c = if i < usize::from(count) { *c } else { TouchpadContact::default() };
                    out.extend_from_slice(&[c.event, 0]);
                    le16(out, unit_u16(c.pressure));
                    out.extend_from_slice(&c.pointer_id.to_le_bytes());
                    le16(out, unit_u16(c.x));
                    le16(out, unit_u16(c.y));
                }
            }
        }
        let size = (out.len() - start - 4) as u32;
        out[start..start + 4].copy_from_slice(&size.to_be_bytes());
    }

    /// The ENet channel the C sends it on.
    pub fn channel(&self) -> u8 {
        match *self {
            Self::EnableHaptics => channel::GENERIC,
            Self::Keyboard { .. } => channel::KEYBOARD,
            // Text shares the keyboard channel so a PC applies keys and text in order
            // (moonlight-common-c 17d684d, GPL-3.0).
            Self::Text(_) => channel::KEYBOARD,
            Self::MouseMove { .. }
            | Self::MousePosition { .. }
            | Self::MouseButton { .. }
            | Self::Scroll { .. }
            | Self::HScroll { .. } => channel::MOUSE,
            Self::Touch { .. } | Self::Touchpad { .. } | Self::TouchpadFrame { .. } => {
                channel::TOUCH
            }
            Self::Pen { .. } => channel::PEN,
            Self::Controller { number, .. } => {
                channel::GAMEPAD_BASE + (number % u16::from(MAX_CONTROLLERS)) as u8
            }
            Self::ControllerArrival { number, .. }
            | Self::ControllerIdentity { number, .. }
            | Self::SpeakerBinding { number, .. }
            | Self::ControllerTouch { number, .. }
            | Self::ControllerBattery { number, .. } => {
                channel::GAMEPAD_BASE + number % MAX_CONTROLLERS
            }
            Self::SteamAttributes(attributes) => {
                channel::GAMEPAD_BASE + attributes.controller % MAX_CONTROLLERS
            }
            Self::ControllerMotion { number, .. } => {
                channel::SENSOR_BASE + number % MAX_CONTROLLERS
            }
        }
    }

    /// The delivery the C uses, before the queue's pen and motion rules: touch and
    /// controller touch moves and hovers may be dropped, everything else is reliable.
    pub fn default_delivery(&self) -> Delivery {
        match *self {
            Self::Touch { event, .. } | Self::ControllerTouch { event, .. }
                if touch_event::is_batchable(event) =>
            {
                Delivery::Unreliable
            }
            _ => Delivery::Reliable,
        }
    }
}

#[cfg(test)]
mod tests;
