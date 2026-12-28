//! How many nits of an HDR picture an iPhone or iPad shows as its normal white.

/// ITU-R BT.2408's reference white.
pub const DEFAULT_NITS: u32 = 203;
pub const MIN_NITS: u32 = 80;
pub const MAX_NITS: u32 = 300;

/// Reference white in the 80-nit units of the PQ and HLG shaders.
pub fn level(nits: u32) -> f32 {
    nits.clamp(MIN_NITS, MAX_NITS) as f32 / 80.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_value_outside_the_range_is_brought_into_it() {
        assert_eq!(level(0), 1.0);
        assert_eq!(level(DEFAULT_NITS).to_bits(), (203.0_f32 / 80.0).to_bits());
        assert_eq!(level(u32::MAX), 3.75);
    }
}
