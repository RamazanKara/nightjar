//! Control stream framing: message types, ENet channels and the encrypted envelope.

use crate::crypto::{ChaCha, Gcm, Key, Origin, TAG_BYTES, control_iv};

/// Control message types of the encrypted (Gen 7, 7.1.431+) control stream.
pub mod ptype {
    /// Start A on the encrypted stream is an IDR request.
    pub const REQUEST_IDR_FRAME: u16 = 0x0302;
    pub const START_B: u16 = 0x0307;
    pub const INVALIDATE_REF_FRAMES: u16 = 0x0301;
    pub const PERIODIC_PING: u16 = 0x0200;
    pub const INPUT_DATA: u16 = 0x0206;
    pub const RUMBLE: u16 = 0x010b;
    /// Extended termination, carrying an HRESULT (or a 16-bit reason from older hosts).
    pub const TERMINATION: u16 = 0x0109;
    pub const HDR_MODE: u16 = 0x010e;
    pub const LTR_FRAME_ACK: u16 = 0x0350;
    /// Sunshine extensions (host to client).
    pub const RUMBLE_TRIGGERS: u16 = 0x5500;
    pub const SET_MOTION_EVENT: u16 = 0x5501;
    pub const SET_RGB_LED: u16 = 0x5502;
    pub const ADAPTIVE_TRIGGERS: u16 = 0x5503;
    /// Vibepollo's Steam Controller (2026) haptic reports and settings writes (host to
    /// client), sent only for a controller whose arrival advertised them.
    pub const STEAM_HAPTIC: u16 = rubylight_protocol::steam_controller::STEAM_HAPTIC_MESSAGE_TYPE;
    pub const STEAM_SETTINGS: u16 =
        rubylight_protocol::steam_controller::STEAM_SETTINGS_MESSAGE_TYPE;
    /// Length of the player lights Sunshine sends under [`STEAM_HAPTIC`]'s number (controller,
    /// lit mask, flashing mask). A Steam haptic report is always longer.
    pub const PLAYER_LEDS_BYTES: usize = 4;
    /// Sunshine's per-frame FEC report (client to host). Shares its id with
    /// [`SET_RGB_LED`], which goes the other way.
    pub const FRAME_FEC_STATUS: u16 = 0x5502;
    /// Apollo's server commands (client to host).
    pub const SERVER_COMMAND: u16 = 0x3000;
    /// Nonary's PCM controller haptics (host to client).
    pub const CONTROLLER_HAPTICS: u16 = 0x5601;
    /// Rubylight's USB controller audio: speaker PCM (host to client), microphone PCM
    /// (client to host) and status (both ways).
    pub const CONTROLLER_SPEAKER: u16 = 0x5533;
    pub const CONTROLLER_MICROPHONE: u16 = 0x5534;
    pub const CONTROLLER_AUDIO_CONTROL: u16 = 0x5535;
    /// Nonary's PlayStation controller speaker PCM (host to client), for a bound controller.
    pub const PS_SPEAKER_PCM: u16 = rubylight_protocol::ps_speaker_pcm::PS_SPEAKER_PCM_MESSAGE_TYPE;
    pub const PHASE_LOCK_REPORT: u16 = rubylight_protocol::phase_lock::REPORT_MESSAGE_TYPE;
    pub const DISPLAY_CAPS: u16 = rubylight_protocol::control::DISPLAY_CAPS_MESSAGE_TYPE;
    pub const RECONFIGURE: u16 = rubylight_protocol::control::RECONFIGURE_MESSAGE_TYPE;
    pub const HOST_TIMING: u16 = rubylight_protocol::control::HOST_TIMING_MESSAGE_TYPE;
    pub const CLOCK_SYNC: u16 = rubylight_protocol::control::CLOCK_SYNC_MESSAGE_TYPE;
    pub const LINK_NOTICE: u16 = rubylight_protocol::control::LINK_NOTICE_MESSAGE_TYPE;
    pub const FEC_REPORT: u16 = rubylight_protocol::fec_report::FEC_REPORT_MESSAGE_TYPE;
    pub const FEC_SUMMARY: u16 = rubylight_protocol::fec_report::FEC_SUMMARY_MESSAGE_TYPE;
    /// Vibepollo / Rubylight capture-clock probe (`0x5510`, 8 B LE, client to host) and reply
    /// (`0x5511`, 24 B LE, host to client). Never sent when Foundation Sunshine `FEC_SUMMARY` is
    /// active (`0x5510`, 12 B BE).
    pub const CAPTURE_CLOCK_REQUEST: u16 =
        rubylight_protocol::capture_latency::CAPTURE_CLOCK_REQUEST_MESSAGE_TYPE;
    pub const CAPTURE_CLOCK_REPLY: u16 =
        rubylight_protocol::capture_latency::CAPTURE_CLOCK_REPLY_MESSAGE_TYPE;
    pub const TRANSPORT_FEEDBACK: u16 =
        rubylight_protocol::transport_feedback::TRANSPORT_FEEDBACK_MESSAGE_TYPE;
    pub const TEXT_INPUT: u16 = rubylight_protocol::text_input::TEXT_INPUT_MESSAGE_TYPE;
    pub const PIPELINE_RATES: u16 = rubylight_protocol::pipeline_rates::PIPELINE_RATES_MESSAGE_TYPE;
    pub const KEYBOARD_LAYOUT: u16 =
        rubylight_protocol::keyboard_layout::KEYBOARD_LAYOUT_MESSAGE_TYPE;
    pub const RATE_CHANGE: u16 = rubylight_protocol::rate_change::RATE_CHANGE_MESSAGE_TYPE;
    /// Moonlight V+'s clipboard sync (both ways), offered to a launch that asked.
    pub const CLIPBOARD_SYNC: u16 = rubylight_protocol::clipboard_sync::CLIPBOARD_SYNC_MESSAGE_TYPE;
    pub const CURSOR_SHAPE_REQUEST: u16 =
        rubylight_protocol::cursor_shape::CURSOR_SHAPE_REQUEST_MESSAGE_TYPE;
    pub const CURSOR_SHAPE: u16 = rubylight_protocol::cursor_shape::CURSOR_SHAPE_MESSAGE_TYPE;
    pub const CURSOR_POSITION: u16 = rubylight_protocol::cursor_shape::CURSOR_POSITION_MESSAGE_TYPE;
    /// Rubylight's Frame Warp: the client's request, then the host's model, tags and mask.
    pub const FRAME_WARP_REQUEST: u16 =
        rubylight_protocol::frame_warp::FRAME_WARP_REQUEST_MESSAGE_TYPE;
    pub const FRAME_WARP_MODEL: u16 = rubylight_protocol::frame_warp::FRAME_WARP_MODEL_MESSAGE_TYPE;
    pub const FRAME_WARP_TAGS: u16 = rubylight_protocol::frame_warp::FRAME_WARP_TAGS_MESSAGE_TYPE;
    pub const FRAME_WARP_MASK: u16 = rubylight_protocol::frame_warp::FRAME_WARP_MASK_MESSAGE_TYPE;
    pub const FRAME_WARP_V2_META: u16 =
        rubylight_protocol::frame_warp_v2::FRAME_WARP_V2_META_MESSAGE_TYPE;
    /// Rubylight's motion cover (both ways).
    pub const MOTION_COVER: u16 = rubylight_protocol::motion_cover::MOTION_COVER_MESSAGE_TYPE;
    /// Rubylight's USB forwarding (both ways).
    pub const USB: u16 = rubylight_protocol::usb::USB_MESSAGE_TYPE;
    /// Rubylight's Quick Suspend: the client's request, the host's state (both ways).
    pub const QUICK_SUSPEND: u16 = rubylight_protocol::quick_suspend::QUICK_SUSPEND_MESSAGE_TYPE;
    /// Rubylight's Stream DVR (both ways): clip and recording requests, the host's state.
    pub const STREAM_DVR: u16 = rubylight_protocol::stream_dvr::DVR_STATE_MESSAGE_TYPE;
    /// Rubylight's launch curtain: the host's state of a game's start (host to client).
    pub const LAUNCH_CURTAIN: u16 =
        rubylight_protocol::launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE;
    /// The Steam game the PC runs, for a launch that asked (host to client).
    pub const RUNNING_GAME: u16 = rubylight_protocol::running_game::RUNNING_GAME_MESSAGE_TYPE;
    pub const ACCESS_NOTICE: u16 = rubylight_protocol::access::ACCESS_UPDATE_MESSAGE_TYPE;
    pub const GUESTS_CHANGED: u16 = rubylight_protocol::guests_changed::GUESTS_CHANGED_MESSAGE_TYPE;
    /// Rubylight's Couch Party Audio routing & spatial mix (both ways).
    pub const PARTY_AUDIO: u16 = rubylight_protocol::party_audio::PARTY_AUDIO_CONTROL_MESSAGE_TYPE;
    /// Rubylight's numbered input (client to host) and its confirmation (host to client).
    pub const INPUT_REPEAT: u16 = rubylight_protocol::input_repeat::INPUT_REPEAT_MESSAGE_TYPE;
    /// A foldable's screen in use, for the size of the host's virtual display (both ways).
    pub const SCREEN_CHANGE: u16 = rubylight_protocol::screen_change::SCREEN_CHANGE_MESSAGE_TYPE;
}

/// ENet channels of the control stream (`CTRL_CHANNEL_*`).
pub mod channel {
    pub const GENERIC: u8 = 0x00;
    /// IDR, LTR ACK and RFI.
    pub const URGENT: u8 = 0x01;
    pub const KEYBOARD: u8 = 0x02;
    pub const MOUSE: u8 = 0x03;
    pub const PEN: u8 = 0x04;
    pub const TOUCH: u8 = 0x05;
    /// Apollo's server commands and controller audio and haptics.
    pub const EXTENSION: u8 = 0x08;
    /// 0x10 to 0x1F by controller number.
    pub const GAMEPAD_BASE: u8 = 0x10;
    /// 0x20 to 0x2F by controller number.
    pub const SENSOR_BASE: u8 = 0x20;
    /// Channels the client opens.
    pub const COUNT: usize = 0x30;
}

/// How ENet delivers a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Acknowledged and resent (`ENET_PACKET_FLAG_RELIABLE`).
    Reliable,
    /// Sequenced, not resent; a late one is dropped (flags 0).
    Unreliable,
    /// Neither sequenced nor resent (`ENET_PACKET_FLAG_UNSEQUENCED`).
    Unsequenced,
}

/// Size of the encrypted envelope header: type 0x0001, length, sequence.
pub const ENCRYPTED_HEADER_BYTES: usize = rubylight_wire::packet::ENCRYPTED_HEADER_BYTES;
/// Envelope type of an encrypted message.
pub const ENCRYPTED_HEADER_TYPE: u16 = rubylight_wire::packet::ENCRYPTED_HEADER_TYPE;
/// The plaintext V2 header inside the envelope: type and payload length.
pub const INNER_HEADER_BYTES: usize = rubylight_wire::packet::INNER_HEADER_BYTES;
/// Largest payload the 16-bit envelope length can carry.
pub const MAX_PAYLOAD: usize = rubylight_wire::packet::MAX_ENCRYPTED_PAYLOAD;

pub use rubylight_wire::packet::{REPLAY_WINDOW, ReplayWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// Shorter than its headers or its declared length.
    Runt,
    /// Not an encrypted envelope; the encrypted stream drops plaintext messages.
    Unencrypted(u16),
    /// The tag did not verify.
    Authentication,
    /// A sequence number seen before or too old to tell.
    Replay(u32),
}

enum WireCipher {
    Aes(Box<Gcm>),
    ChaCha(Box<ChaCha>),
}

/// Seals client messages. One sequence counter runs across every message and channel,
/// input included, and supplies the AEAD IV.
pub struct Sealer {
    cipher: WireCipher,
    v2: bool,
    next_sequence: Option<u32>,
}

impl Sealer {
    pub fn new(key: &Key, v2: bool) -> Self {
        Self {
            cipher: WireCipher::Aes(Box::new(Gcm::new(key))),
            v2,
            next_sequence: Some(0),
        }
    }

    pub fn new_chacha20(key: &[u8; 32]) -> Self {
        Self {
            cipher: WireCipher::ChaCha(Box::new(ChaCha::new(key))),
            v2: true,
            next_sequence: Some(0),
        }
    }

    pub fn next_sequence(&self) -> u32 {
        self.next_sequence.unwrap_or(u32::MAX)
    }

    /// Whether all 2^32 control-stream sequence numbers have been used.
    pub fn is_exhausted(&self) -> bool {
        self.next_sequence.is_none()
    }

    /// The datagram for one message: envelope header, tag, then the encrypted V2 header and
    /// payload. `None` when the payload does not fit the envelope or the sequence space is exhausted.
    pub fn seal(&mut self, message_type: u16, payload: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        self.seal_into(message_type, payload, &mut out)
            .then_some(out)
    }

    /// Seals one message into `out` (replacing its contents), returning `false` without
    /// advancing the sequence number when `payload` does not fit the envelope, or when the
    /// 32-bit sequence space is exhausted (preventing AEAD nonce reuse).
    pub fn seal_into(&mut self, message_type: u16, payload: &[u8], out: &mut Vec<u8>) -> bool {
        let Some(sequence) = self.next_sequence else {
            out.clear();
            return false;
        };
        if payload.len() > MAX_PAYLOAD {
            return false;
        }
        let iv = control_iv(sequence, self.v2, Origin::Client);
        let body = INNER_HEADER_BYTES + payload.len();
        out.clear();
        out.reserve(ENCRYPTED_HEADER_BYTES + TAG_BYTES + body);
        out.extend_from_slice(&ENCRYPTED_HEADER_TYPE.to_le_bytes());
        out.extend_from_slice(&((4 + TAG_BYTES + body) as u16).to_le_bytes());
        out.extend_from_slice(&sequence.to_le_bytes());
        out.extend_from_slice(&[0; TAG_BYTES]);
        out.extend_from_slice(&message_type.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(payload);
        let start = ENCRYPTED_HEADER_BYTES + TAG_BYTES;
        let sealed = match &self.cipher {
            WireCipher::Aes(gcm) => gcm.seal_in_place(iv.as_slice(), &mut out[start..]),
            WireCipher::ChaCha(chacha) => {
                let nonce: &[u8; 12] = iv.as_slice().try_into().expect("12-byte v2 IV");
                chacha.seal_in_place(nonce, &[], &mut out[start..])
            }
        };
        let Ok(tag) = sealed else {
            out.clear();
            return false;
        };
        out[ENCRYPTED_HEADER_BYTES..start].copy_from_slice(&tag);
        self.next_sequence = sequence.checked_add(1);
        true
    }
}

/// Opens host messages.
pub struct Opener {
    cipher: WireCipher,
    v2: bool,
    replay: ReplayWindow,
    /// Decryption target kept across messages ([`Opener::open_into`]).
    pub(super) scratch: Vec<u8>,
}

impl Opener {
    pub fn new(key: &Key, v2: bool) -> Self {
        Self {
            cipher: WireCipher::Aes(Box::new(Gcm::new(key))),
            v2,
            replay: ReplayWindow::default(),
            scratch: Vec::new(),
        }
    }

    pub fn new_chacha20(key: &[u8; 32]) -> Self {
        Self {
            cipher: WireCipher::ChaCha(Box::new(ChaCha::new(key))),
            v2: true,
            replay: ReplayWindow::default(),
            scratch: Vec::new(),
        }
    }

    /// Returns the message type and payload. As in moonlight-common-c, bytes past the
    /// envelope's declared length are ignored, and so is the inner length field.
    pub fn open(&mut self, datagram: &[u8]) -> Result<(u16, Vec<u8>), OpenError> {
        let (message_type, end) = self.open_into(datagram)?;
        Ok((message_type, self.scratch[INNER_HEADER_BYTES..end].to_vec()))
    }

    /// As [`Opener::open`], decrypting into [`Opener::scratch`]: returns the message type and
    /// the end of the payload in it, so that a frame needs no allocation.
    pub fn open_into(&mut self, datagram: &[u8]) -> Result<(u16, usize), OpenError> {
        if datagram.len() < 2 {
            return Err(OpenError::Runt);
        }
        let kind = u16::from_le_bytes([datagram[0], datagram[1]]);
        if kind != ENCRYPTED_HEADER_TYPE {
            return Err(OpenError::Unencrypted(kind));
        }
        if datagram.len() < ENCRYPTED_HEADER_BYTES {
            return Err(OpenError::Runt);
        }
        let length = usize::from(u16::from_le_bytes([datagram[2], datagram[3]]));
        if datagram.len() < length + 4 || length < 4 + TAG_BYTES + INNER_HEADER_BYTES {
            return Err(OpenError::Runt);
        }
        let sequence = u32::from_le_bytes([datagram[4], datagram[5], datagram[6], datagram[7]]);
        let iv = control_iv(sequence, self.v2, Origin::Host);
        let tag = &datagram[ENCRYPTED_HEADER_BYTES..ENCRYPTED_HEADER_BYTES + TAG_BYTES];
        let ciphertext = &datagram[ENCRYPTED_HEADER_BYTES + TAG_BYTES..length + 4];
        let opened = match &self.cipher {
            WireCipher::Aes(gcm) => {
                gcm.open_into(iv.as_slice(), tag, ciphertext, &mut self.scratch)
            }
            WireCipher::ChaCha(chacha) => {
                let nonce: &[u8; 12] = iv.as_slice().try_into().expect("12-byte v2 IV");
                chacha.open_into(nonce, &[], tag, ciphertext, &mut self.scratch)
            }
        };
        opened.map_err(|_| OpenError::Authentication)?;
        if !self.replay.accept(sequence) {
            return Err(OpenError::Replay(sequence));
        }
        let message_type = u16::from_le_bytes([self.scratch[0], self.scratch[1]]);
        Ok((message_type, self.scratch.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_wire::packet;

    const KEY: Key = *b"fedcba9876543210";

    #[test]
    fn sealed_messages_decrypt_with_the_host() {
        for v2 in [true, false] {
            let mut sealer = Sealer::new(&KEY, v2);
            for sequence in 0..3u32 {
                let payload = vec![sequence as u8; 5 + sequence as usize];
                let datagram = sealer.seal(0x5531, &payload).unwrap();
                let (seq, kind, body) = packet::decrypt_control(&KEY, &datagram, v2).unwrap();
                assert_eq!((seq, kind, body), (sequence, 0x5531, payload));
            }
            assert_eq!(sealer.next_sequence(), 3);
        }
    }

    #[test]
    fn large_payloads_seal_and_oversized_ones_do_not() {
        let mut sealer = Sealer::new(&KEY, true);
        let payload = vec![0xa5; 972];
        let datagram = sealer.seal(0x5534, &payload).unwrap();
        assert_eq!(
            packet::decrypt_control(&KEY, &datagram, true).unwrap().2,
            payload
        );
        assert!(sealer.seal(1, &vec![0; MAX_PAYLOAD + 1]).is_none());
        assert_eq!(sealer.next_sequence(), 1);
    }

    #[test]
    fn host_messages_open_and_replays_fail() {
        let mut opener = Opener::new(&KEY, true);
        let datagram = packet::encrypted_control(&KEY, 7, 0x010b, &[1, 2, 3], true).unwrap();
        assert_eq!(opener.open(&datagram), Ok((0x010b, vec![1, 2, 3])));
        assert_eq!(opener.open(&datagram), Err(OpenError::Replay(7)));
        let older = packet::encrypted_control(&KEY, 3, 0x010e, &[0], true).unwrap();
        assert_eq!(opener.open(&older), Ok((0x010e, vec![0])));

        let mut tampered = packet::encrypted_control(&KEY, 8, 0x010b, &[1], true).unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x40;
        assert_eq!(opener.open(&tampered), Err(OpenError::Authentication));
        // The tampered copy did not burn the sequence number.
        let genuine = packet::encrypted_control(&KEY, 8, 0x010b, &[1], true).unwrap();
        assert!(opener.open(&genuine).is_ok());

        assert_eq!(
            opener.open(&[0x0b, 0x01, 0, 0]),
            Err(OpenError::Unencrypted(0x010b))
        );
        assert_eq!(opener.open(&datagram[..20]), Err(OpenError::Runt));
        let mut trailing = packet::encrypted_control(&KEY, 9, 0x010b, &[4], true).unwrap();
        trailing.extend_from_slice(&[0xee; 3]);
        assert_eq!(opener.open(&trailing), Ok((0x010b, vec![4])));

        let mut legacy = Opener::new(&KEY, false);
        let datagram = packet::encrypted_control(&KEY, 300, 0x0109, &[0, 0, 0, 0], false).unwrap();
        assert_eq!(legacy.open(&datagram), Ok((0x0109, vec![0; 4])));
    }

    #[test]
    fn replay_window_accepts_late_unseen_sequences() {
        let mut window = ReplayWindow::default();
        assert!(window.accept(10));
        assert!(window.accept(500));
        assert!(window.accept(11));
        assert!(!window.accept(11));
        assert!(window.accept(4000));
        assert!(window.accept(20_000));
        assert!(!window.accept(20_000 - REPLAY_WINDOW));
        assert!(window.accept(100_000));
        assert!(window.accept(99_999));
        assert!(!window.accept(99_999));
    }

    #[test]
    fn sealer_fails_closed_when_32_bit_sequence_space_is_exhausted() {
        let mut sealer = Sealer::new(&KEY, true);
        sealer.next_sequence = Some(u32::MAX - 1);
        assert!(!sealer.is_exhausted());

        let msg_a = sealer.seal(0x5531, b"a").expect("u32::MAX - 1 seals");
        let (seq_a, _, _) = packet::decrypt_control(&KEY, &msg_a, true).unwrap();
        assert_eq!(seq_a, u32::MAX - 1);
        assert!(!sealer.is_exhausted());

        let msg_b = sealer.seal(0x5531, b"b").expect("u32::MAX seals");
        let (seq_b, _, _) = packet::decrypt_control(&KEY, &msg_b, true).unwrap();
        assert_eq!(seq_b, u32::MAX);
        assert!(sealer.is_exhausted());

        let mut buf = vec![0xaa; 8];
        assert!(!sealer.seal_into(0x5531, b"c", &mut buf));
        assert!(buf.is_empty());
        assert!(sealer.seal(0x5531, b"d").is_none());
    }
}
