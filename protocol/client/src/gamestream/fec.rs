//! Moonlight audio parity coefficients and video FEC negotiation.
//!
//! The audio matrix is ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).

use crate::fec::FecScheme;

/// The parity matrix GFE and Sunshine use for the 4+2 audio FEC blocks.
pub const AUDIO_PARITY_MATRIX: [u8; 8] = [0x77, 0x40, 0x38, 0x0e, 0xc7, 0xa7, 0x0d, 0x6c];

impl FecScheme {
    /// The scheme to ask for: GF(2^16) only when the host's DESCRIBE offered it
    /// (`rubylight_protocol::fec_gf16::DESCRIBE_ATTRIBUTE`) and this engine wants it. A host that
    /// offers nothing keeps GF(2^8), with no ANNOUNCE line.
    pub fn choose(offered: bool, wanted: bool) -> Self {
        if offered && wanted {
            Self::Gf16
        } else {
            Self::Gf8
        }
    }

    /// The ANNOUNCE line that asks for this scheme; none for GF(2^8).
    pub fn announce_line(self) -> Option<String> {
        use rubylight_protocol::fec_gf16::ANNOUNCE_ATTRIBUTE;
        (self == Self::Gf16).then(|| format!("a={ANNOUNCE_ATTRIBUTE}:1\r\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fec::MAX_SHARDS;

    #[test]
    fn gf16_is_asked_for_only_when_offered_and_wanted() {
        assert_eq!(FecScheme::default(), FecScheme::Gf8);
        for (offered, wanted) in [(false, false), (false, true), (true, false)] {
            let scheme = FecScheme::choose(offered, wanted);
            assert_eq!(scheme, FecScheme::Gf8);
            assert_eq!(scheme.announce_line(), None);
            assert_eq!(scheme.max_block_shards(), MAX_SHARDS);
        }
        let gf16 = FecScheme::choose(true, true);
        assert_eq!(
            gf16.announce_line().as_deref(),
            Some("a=x-rl-video[0].fecGf16:1\r\n")
        );
        assert_eq!(gf16.max_block_shards(), 16_384);
    }
}
