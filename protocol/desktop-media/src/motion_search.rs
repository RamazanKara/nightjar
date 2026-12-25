//! Ways to find the motion between two decoded pictures that the graphics card or its driver
//! offers, for frame generation (`docs/designs/42-frame-generation.md`,
//! `nightjar_core::frame_gen` is the contract).
//!
//! A search is made for one picture size and is given each new luma picture once; it keeps the
//! one before itself. It never waits: it is asked later whether the vectors are there, so no
//! real picture stands behind it in a queue. Every failure carries its reason, for the log and
//! for the next search.
//!
//! - [`d3d12`]: `ID3D12VideoMotionEstimator`, any vendor (Windows).
//! - [`nvof`]: the NVIDIA Optical Flow library on a Direct3D 11 device of its own (Windows;
//!   the rules around its calls are tested on every system against a fake driver).
//! - [`vk_nv`]: `VK_NV_optical_flow` for the Linux Vulkan device (tested the same way).

#[cfg(windows)]
pub mod d3d11;
#[cfg(windows)]
pub mod d3d12;
#[cfg(any(windows, test))]
pub mod nvof;
// For Linux; as wide as `stream::pyrowave_sdk::zero_copy`, which asks cards for it.
#[cfg(any(unix, test, feature = "test-support"))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod vk_nv;

use nightjar_core::frame_gen::BLOCK;

/// How a driver's vectors become the contract's: one per [`BLOCK`], in pixels, what the newest
/// picture shows at `p` having been at `p - v`. Read by `reduce_motion.hlsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reduce {
    /// The driver's vectors in use, across and down.
    pub found: [u32; 2],
    /// So many of them, across and down, make one block.
    pub ratio: u32,
    /// From the driver's unit and direction to the contract's.
    pub scale: f32,
}

impl Reduce {
    /// For a picture of `size` searched in blocks of `grid` pixels, one of the driver's units
    /// being `scale` of the contract's pixels.
    pub fn new(size: (u32, u32), grid: u32, scale: f32) -> Self {
        Self {
            found: [size.0.div_ceil(grid), size.1.div_ceil(grid)],
            ratio: BLOCK as u32 / grid,
            scale,
        }
    }
}

/// The blocks of a picture, across and down.
pub fn blocks(size: (u32, u32)) -> (u32, u32) {
    (size.0.div_ceil(BLOCK as u32), size.1.div_ceil(BLOCK as u32))
}

/// What a search did with a new picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fed {
    /// There was none before it to compare with.
    First,
    /// It is being compared with the one before.
    Searching,
    /// The last search still runs: this picture was left out, and the next one starts anew.
    Busy,
}

/// Which of a search's two input pictures is next, and whether the other one is its predecessor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Turn {
    newest: usize,
    /// Pictures in a row, up to two: with two there is a pair, with three also older vectors.
    held: u32,
    /// `held` before the newest picture came.
    was: u32,
}

impl Turn {
    /// The slot the next picture goes into.
    fn next(&self) -> usize {
        self.newest ^ 1
    }

    /// The next picture is in its slot. True when there is a pair to compare.
    fn taken(&mut self) -> bool {
        self.newest = self.next();
        self.was = self.held;
        self.held = (self.held + 1).min(3);
        self.held >= 2
    }

    /// Whether the vectors before these belong to the picture before: they may be a hint.
    fn hinted(&self) -> bool {
        self.held >= 3
    }

    /// The newest picture showed the same as the one before: the next one takes its slot. Once for a
    /// picture that was taken.
    fn again(&mut self) {
        if self.held >= 2 {
            self.newest = self.next();
            self.held = self.was;
        }
    }

    /// The driver's own vectors before the next search are not of the picture before.
    fn without_hint(&mut self) {
        self.held = self.held.min(1);
    }

    /// The pictures kept have nothing to do with the next one.
    fn forget(&mut self) {
        self.held = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_picture_makes_a_pair_and_the_third_has_a_hint() {
        let mut turn = Turn::default();
        let first = turn.next();
        assert!(!turn.taken() && turn.newest == first);
        let second = turn.next();
        assert_ne!(first, second, "the first picture is kept");
        assert!(turn.taken() && !turn.hinted());
        assert!(turn.taken() && turn.hinted());
        assert_eq!(turn.newest, first);
        turn.forget();
        assert!(!turn.taken(), "after a gap the pair starts anew");
        assert!(turn.taken() && !turn.hinted(), "and so do the hints");
    }

    #[test]
    fn a_picture_sent_again_gives_its_slot_to_the_next() {
        let mut turn = Turn::default();
        turn.taken();
        turn.again();
        assert_eq!((turn.held, turn.newest), (1, 1), "nothing was compared yet");
        turn.taken();
        let (held, repeat) = (turn.newest, turn.next());
        assert!(turn.taken());
        turn.again();
        assert_eq!(turn.newest, held, "the last new picture stays");
        assert_eq!(turn.next(), repeat);
        assert!(turn.taken() && turn.hinted(), "with its own vectors");
        turn.again();
        turn.without_hint();
        assert!(turn.taken() && !turn.hinted());
    }

    #[test]
    fn partial_blocks_count() {
        assert_eq!(blocks((1920, 1080)), (120, 68));
        assert_eq!(blocks((640, 384)), (40, 24));
        let reduce = Reduce::new((1920, 1080), 4, -1.0 / 32.0);
        assert_eq!((reduce.found, reduce.ratio), ([480, 270], 4));
        assert_eq!(Reduce::new((1920, 1080), 16, 0.25).ratio, 1);
    }

    #[test]
    fn the_shader_reads_what_reduce_writes() {
        let shader = include_str!("reduce_motion.hlsl");
        assert_eq!(std::mem::size_of::<Reduce>(), 16);
        assert!(shader.contains("uint2 foundSize; uint ratio; float unitScale;"));
    }
}
