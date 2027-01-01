//! Input packet layouts (`Input.h`). Every packet starts with its length after the length
//! field (big-endian) and a little-endian magic; the fields that follow are little-endian
//! except mouse motion and scroll, which are big-endian.

use crate::control::wire::channel;
pub use crate::input::event::*;

pub use rubylight_wire::input::magic;

const _: () = assert!(touchpad::MAX_FRAME_CONTACTS == rubylight_wire::input::MAX_CONTACTS);

/// moonlight-common-c's `normalizedFloatToUint16`.
fn unit_u16(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

/// GameStream encoding and delivery of a queued event.
pub trait InputWire {
    fn magic(&self) -> u32;
    fn encode(&self, sunshine: bool) -> Vec<u8>;
    fn encode_into(&self, sunshine: bool, out: &mut Vec<u8>);
    fn append_encoded(&self, sunshine: bool, out: &mut Vec<u8>);
    fn channel(&self) -> u8;
}

impl InputWire for InputEvent {
    fn magic(&self) -> u32 {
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
    fn encode(&self, sunshine: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        self.encode_into(sunshine, &mut out);
        out
    }

    /// Encodes the packet into `out` (replacing its contents), avoiding a per-event allocation
    /// for callers that reuse a buffer.
    fn encode_into(&self, sunshine: bool, out: &mut Vec<u8>) {
        out.clear();
        self.append_encoded(sunshine, out);
    }

    /// Appends the encoded packet to `out`, letting callers batch multiple encoded packets into
    /// one reusable flat buffer with zero per-packet heap allocations.
    fn append_encoded(&self, sunshine: bool, out: &mut Vec<u8>) {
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
    fn channel(&self) -> u8 {
        match self.group() {
            Group::Generic => channel::GENERIC,
            Group::Keyboard => channel::KEYBOARD,
            Group::Mouse => channel::MOUSE,
            Group::Touch => channel::TOUCH,
            Group::Pen => channel::PEN,
            Group::Controller(number) => channel::GAMEPAD_BASE + number,
            Group::Sensor(number) => channel::SENSOR_BASE + number,
        }
    }
}

#[cfg(test)]
mod tests;
