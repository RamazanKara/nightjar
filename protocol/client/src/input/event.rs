//! Input events and their ordering before a transport encodes them.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from packet encoding on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

pub mod feature {
    /// Touch and pen events.
    pub const PEN_TOUCH_EVENTS: u32 = 0x01;
    /// Controller touchpad and motion events.
    pub const CONTROLLER_TOUCH_EVENTS: u32 = 0x02;
    /// A laptop touchpad's raw contacts, one per packet (Foundation Sunshine,
    /// `LI_FF_TOUCHPAD_EVENTS`).
    pub const TOUCHPAD_EVENTS: u32 = 0x10;
    /// A laptop touchpad's contacts of one hardware frame in one packet
    /// (`LI_FF_TOUCHPAD_FRAME_EVENTS`).
    pub const TOUCHPAD_FRAME_EVENTS: u32 = 0x20;
}

/// How to handle loss and reordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Reliable,
    Unreliable,
    Unsequenced,
}

/// Events in one group cannot overtake a pending reliable event in that group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Generic,
    Keyboard,
    Mouse,
    Pen,
    Touch,
    Controller(u8),
    Sensor(u8),
}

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
    pub fn group(&self) -> Group {
        match *self {
            Self::EnableHaptics => Group::Generic,
            Self::Keyboard { .. } => Group::Keyboard,
            // Text shares the keyboard channel so a PC applies keys and text in order
            // (moonlight-common-c 17d684d, GPL-3.0).
            Self::Text(_) => Group::Keyboard,
            Self::MouseMove { .. }
            | Self::MousePosition { .. }
            | Self::MouseButton { .. }
            | Self::Scroll { .. }
            | Self::HScroll { .. } => Group::Mouse,
            Self::Touch { .. } | Self::Touchpad { .. } | Self::TouchpadFrame { .. } => Group::Touch,
            Self::Pen { .. } => Group::Pen,
            Self::Controller { number, .. } => {
                Group::Controller((number % u16::from(MAX_CONTROLLERS)) as u8)
            }
            Self::ControllerArrival { number, .. }
            | Self::ControllerIdentity { number, .. }
            | Self::SpeakerBinding { number, .. }
            | Self::ControllerTouch { number, .. }
            | Self::ControllerBattery { number, .. } => Group::Controller(number % MAX_CONTROLLERS),
            Self::SteamAttributes(attributes) => {
                Group::Controller(attributes.controller % MAX_CONTROLLERS)
            }
            Self::ControllerMotion { number, .. } => Group::Sensor(number % MAX_CONTROLLERS),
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
