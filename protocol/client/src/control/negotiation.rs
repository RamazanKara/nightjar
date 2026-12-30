//! What the host supports, from its serverinfo version and RTSP DESCRIBE answer.

/// Sunshine feature flags (`x-ss-general.featureFlags`), host to client.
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

/// Sunshine encryption flags (`x-ss-general.encryption*`).
pub mod encryption {
    pub const CONTROL_V2: u32 = 0x01;
    pub const VIDEO: u32 = 0x02;
    pub const AUDIO: u32 = 0x04;
    /// Apollo's and Rubylight's microphone stream.
    pub const MICROPHONE: u32 = 0x08;
}

/// The negotiated facts the control and input streams depend on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostCapabilities {
    /// The serverinfo `appversion` quad; Sunshine-family hosts send a negative fourth part.
    pub app_version: [i32; 4],
    /// `x-ss-general.featureFlags`.
    pub feature_flags: u32,
    /// Encryption the session enabled (`encryption::*`).
    pub encryption_enabled: u32,
    /// Rubylight control messages from `a=x-rl-control`.
    pub control_messages: Vec<u16>,
    /// The host takes roaming probes (`a=x-rl-roaming`); without it the client sends none.
    pub client_roaming: bool,
    /// The host takes direct-UDP continuous input (`a=x-rl-direct-input`).
    pub direct_input: bool,
    /// Both peers opted into Wi-Fi frame progress in the periodic ping.
    pub progress_ping: bool,
    /// The host advertised `CursorShapeVersion` 2: it accepts a cursor request edge above 96
    /// and may send version 2 images carrying the original extent of a shrunk cursor.
    pub cursor_shape_large: bool,
    /// The host advertised `CursorShapeVersion` 3: a cursor request may ask for cursor state,
    /// and `0x5542` then carries a `CursorState`.
    pub cursor_state: bool,
}

impl HostCapabilities {
    /// Only take the combined SETUP from an authenticated DESCRIBE on a host
    /// that explicitly allows independent SETUPs.
    pub(crate) fn rtsp_setup(
        encrypted: bool,
        parallel: bool,
        headers: &[(String, String)],
    ) -> Option<rubylight_protocol::rtsp_parallel::Setup> {
        use rubylight_protocol::rtsp_parallel::{SETUP_HEADER, Setup};
        if !encrypted || !parallel {
            return None;
        }
        let mut offers = headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(SETUP_HEADER));
        let (_, value) = offers.next()?;
        if offers.next().is_some() {
            return None;
        }
        Setup::from_header(value)
    }

    pub fn version_at_least(&self, major: i32, minor: i32, patch: i32) -> bool {
        let [a, b, c, _] = self.app_version;
        a > major || (a == major && b > minor) || (a == major && b == minor && c >= patch)
    }

    /// Sunshine and its forks (Apollo, Vibepollo, Rubylight).
    pub fn is_sunshine(&self) -> bool {
        self.app_version[3] < 0
    }

    /// Whether the control stream is encrypted (GFE 3.22 and every Sunshine host).
    pub fn encrypted_control(&self) -> bool {
        self.version_at_least(7, 1, 431)
    }

    /// Whether control messages use 12-byte IVs.
    pub fn control_v2(&self) -> bool {
        self.encryption_enabled & encryption::CONTROL_V2 != 0
    }

    pub fn has_feature(&self, flag: u32) -> bool {
        self.feature_flags & flag != 0
    }

    /// Whether the host named `message_type` in `a=x-rl-control`.
    pub fn supports_control_message(&self, message_type: u16) -> bool {
        self.control_messages.contains(&message_type)
    }

    /// Whether the host takes numbered input (`rubylight_protocol::input_repeat`): direct
    /// datagrams that repeat what it has not confirmed.
    pub fn repeats_input(&self) -> bool {
        self.direct_input
            && self.sunshine_extensions()
            && self.supports_control_message(super::wire::ptype::INPUT_REPEAT)
    }

    /// Whether a Sunshine extension message may be sent: a Sunshine host on the encrypted
    /// control stream, as the C checks for every 0x55xx message.
    pub fn sunshine_extensions(&self) -> bool {
        self.is_sunshine() && self.encrypted_control()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_flags() {
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            encryption_enabled: encryption::CONTROL_V2,
            feature_flags: feature::PEN_TOUCH_EVENTS,
            control_messages: vec![0x5531],
            client_roaming: false,
            direct_input: false,
            progress_ping: false,
            cursor_shape_large: false,
            cursor_state: false,
        };
        assert!(caps.is_sunshine() && caps.encrypted_control() && caps.control_v2());
        assert!(caps.sunshine_extensions());
        assert!(caps.has_feature(feature::PEN_TOUCH_EVENTS));
        assert!(!caps.has_feature(feature::CONTROLLER_TOUCH_EVENTS));
        assert!(caps.supports_control_message(0x5531) && !caps.supports_control_message(0x5530));
        let gfe = HostCapabilities {
            app_version: [7, 1, 409, 0],
            ..Default::default()
        };
        assert!(!gfe.is_sunshine() && !gfe.encrypted_control() && gfe.version_at_least(7, 1, 409));
    }
}
