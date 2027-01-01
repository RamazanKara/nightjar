//! The PCM layout shared by Nonary's controller haptics (0x5601) and Rubylight's controller
//! speaker and microphone messages (0x5533, 0x5534), from Nonary's `ControllerHaptics.h`
//! (Nonary/moonlight-common-c 4ea115e8, GPL-3.0), the layout's definition.
//!
//! Little-endian: version 1, format 1 (48 kHz S16LE stereo), controller, sequence, frame
//! count, reserved 0, then interleaved left/right samples.

pub const HEADER_BYTES: usize = rubylight_wire::haptics::HEADER_BYTES;
pub const MAX_FRAMES: usize = rubylight_wire::haptics::FRAMES;
pub const FRAME_BYTES: usize = rubylight_wire::haptics::FRAME_BYTES;
pub const MAX_PAYLOAD: usize = rubylight_wire::haptics::MAX_PAYLOAD;
/// Controller capability flag (`LI_CCAP_HAPTICS_PCM`) of an arrival event.
pub const CAPABILITY: u16 = rubylight_wire::haptics::CAPABILITY;

/// One PCM block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pcm {
    pub controller: u16,
    pub sequence: u32,
    /// Interleaved S16LE stereo samples, `frames * 4` bytes.
    pub samples: Vec<u8>,
}

impl Pcm {
    pub fn frames(&self) -> usize {
        self.samples.len() / FRAME_BYTES
    }
}

/// `MlHapticsValidate`.
pub fn validate(payload: &[u8]) -> bool {
    rubylight_wire::haptics::validate_pcm(payload)
}

pub fn decode(payload: &[u8]) -> Option<Pcm> {
    let (controller, sequence, samples) = rubylight_wire::haptics::parse_pcm(payload)?;
    Some(Pcm {
        controller,
        sequence,
        samples: samples.to_vec(),
    })
}

/// `None` for a controller over 15 or samples that are not 1 to 240 whole frames.
pub fn encode(controller: u16, sequence: u32, samples: &[u8]) -> Option<Vec<u8>> {
    rubylight_wire::haptics::encode_pcm(controller, sequence, samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_frames_decode() {
        let frame = rubylight_wire::haptics::Frame {
            id: 4,
            sequence: 1234,
            created: std::time::Instant::now(),
            samples: vec![7; 16],
        };
        let payload = frame.payload().unwrap();
        let pcm = decode(&payload).unwrap();
        assert_eq!((pcm.controller, pcm.sequence, pcm.frames()), (4, 1234, 4));
        assert_eq!(encode(4, 1234, &[7; 16]).unwrap(), payload);
    }

    #[test]
    fn rejects_malformed_blocks() {
        let good = encode(1, 1, &[0; 8]).unwrap();
        assert!(validate(&good));
        for (at, value) in [(0, 2), (1, 0), (2, 16), (10, 1)] {
            let mut bad = good.clone();
            bad[at] = value;
            assert!(!validate(&bad), "byte {at}");
        }
        assert!(!validate(&good[..good.len() - 4]));
        assert!(encode(16, 0, &[0; 4]).is_none());
        assert!(encode(0, 0, &[]).is_none());
        assert!(encode(0, 0, &[0; 5]).is_none());
        assert!(encode(0, 0, &vec![0; (MAX_FRAMES + 1) * 4]).is_none());
        assert!(encode(0, 0, &vec![0; MAX_FRAMES * 4]).is_some());
    }
}
