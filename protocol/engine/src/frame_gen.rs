//! Frame generation on the client: what every platform's search and presenter agree on
//! (`docs/designs/42-frame-generation.md`).
//!
//! The device predicts how the picture goes on from the last two decoded ones and draws that on
//! the refreshes until the next one is there. No picture is ever held back for it.
//!
//! A search is given two luma pictures and answers with one [`Vector`] per block. How it finds
//! them (own shader, Qualcomm, Direct3D 12, NVIDIA, Apple) is its own business; that it does is
//! shown on the device by the pair of pictures from [`test_pictures`] and [`passes`].

use std::time::Duration;

pub mod repeats;

/// Where the block's content went from the previous picture to the newest, in pixels of the
/// searched luma picture, right and down positive: what the newest shows at `p` was at `p - v`
/// in the one before.
pub type Vector = [f32; 2];

/// The block edge the shared passes work with, in searched pixels. A search with other blocks
/// is sampled at these blocks' centres.
pub const BLOCK: usize = 16;
/// The longest edge of a searched picture: larger ones are halved until they fit.
pub const MAX_SEARCH_EDGE: u32 = 1920;
/// The longest edges tried in turn where the picture is searched too slowly at the one before
/// ([`search_sizes`]).
pub const SMALLER_SEARCH_EDGES: [u32; 2] = [1280, 960];
/// The most of a refresh that luma, search and check may take at a stream's start, by a graphics chip that
/// does nothing else and runs at its full clock. In a stream it saves power between pictures and takes two
/// or three times as long: what counts there is that the work is done in time.
pub const MOST_OF_REFRESH: u32 = 4;
/// Qualcomm's driver search (`GL_QCOM_motion_estimation`) is timed by wall clock during an active stream
/// rather than on an idle full-clock GPU, so steady-state stays close to the probe time instead of
/// scaling 2-3x slower. A third of the refresh (80 % = 26.7 % for Automatic/stand-in, 33.3 % by hand)
/// still leaves wide headroom under `CostGuard` while rejecting genuinely slow GPUs.
pub const QUALCOMM_MOST_OF_REFRESH: u32 = 3;
/// A picture is moved on by at most this many picture periods, then it stands still.
pub const MAX_PHASE: f32 = 1.0;
/// Below this phase the picture is drawn as it came.
pub const MIN_PHASE: f32 = 0.1;

/// The ways to find the motion, the likely fastest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Search {
    /// `VK_NV_optical_flow` or the Optical Flow SDK's own library.
    NvidiaOpticalFlow,
    /// `GL_QCOM_motion_estimation`.
    Qualcomm,
    /// `VTMotionEstimationSession`.
    VideoToolbox,
    /// `ID3D12VideoMotionEstimator`.
    Direct3D12,
    /// Our own block search in a shader: everywhere, and what is left when nothing else passes.
    Shader,
}

impl Search {
    /// The name in the log and the overlay.
    pub const fn name(self) -> &'static str {
        match self {
            Self::NvidiaOpticalFlow => "NVIDIA optical flow",
            Self::Qualcomm => "Qualcomm motion estimation",
            Self::VideoToolbox => "VideoToolbox",
            Self::Direct3D12 => "Direct3D 12 motion estimation",
            Self::Shader => "shader",
        }
    }

    /// Share divisor of `refresh` allowed during the start-of-stream probe ([`fits`]).
    pub const fn most_of_refresh(self) -> u32 {
        match self {
            Self::Qualcomm => QUALCOMM_MOST_OF_REFRESH,
            Self::NvidiaOpticalFlow | Self::VideoToolbox | Self::Direct3D12 | Self::Shader => {
                MOST_OF_REFRESH
            }
        }
    }
}

/// How the person wants the motion found, besides Off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Method {
    /// The fastest search that is right.
    #[default]
    Automatic,
    /// Our own shader.
    Own,
    /// A search of the graphics chip or its driver, the fastest right one.
    Chip,
}

impl Method {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Own, Self::Chip];

    /// The stored value on Android; "off" is not a method.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Own => "own",
            Self::Chip => "chip",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.name() == name)
    }

    /// Whether `search` is what was asked for. Another one stands in, with a notice, where none of those
    /// works.
    pub const fn wants(self, search: Search) -> bool {
        match self {
            Self::Automatic => true,
            Self::Own => matches!(search, Search::Shader),
            Self::Chip => !matches!(search, Search::Shader),
        }
    }

    /// Whether `search` is tried at all. Two only for a person who asks for the chip's own. NVIDIA's runs
    /// in the driver's own library, where a fault ends the whole app, and nobody has run it on such a card
    /// yet. VideoToolbox's finds each vector on 4 x 4 pixels: thin lines and plain areas, which the test
    /// pictures do not have, may stand still while the rest moves.
    pub const fn tries(self, search: Search) -> bool {
        matches!(self, Self::Chip)
            || !matches!(search, Search::NvidiaOpticalFlow | Search::VideoToolbox)
    }
}

/// One search's answer to the test pictures on this device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trial {
    pub search: Search,
    /// What the pictures are searched at, one of [`search_sizes`].
    pub size: (u32, u32),
    /// Share of right blocks, from [`score`], or [`score_at`] for a smaller size.
    pub right: f32,
    /// GPU time of one picture's luma, search and check at this size.
    pub took: Duration,
}

/// Whether a trial is right and fast enough to begin with. Automatic, and what stands in for a choice,
/// leave a margin: 80 % of the search's probe budget ([`Search::most_of_refresh`], [`MOST_OF_REFRESH`]
/// or [`QUALCOMM_MOST_OF_REFRESH`]). What is just under the limit in one stream would be over it in the
/// next, and frame generation on and off by turns. A search chosen by hand may take all of it.
///
/// `refresh`, here and in [`choose`] and [`try_sizes`], is the time the work is measured against: the
/// screen's refresh, or half of the time between two pictures of the stream where that is longer and the
/// platform draws from a motion only once it is there. The caller works that out; nothing here does again.
pub fn fits(trial: &Trial, refresh: Duration, method: Method) -> bool {
    let by_hand = method != Method::Automatic && method.wants(trial.search);
    let percent = if by_hand { 100 } else { 80 };
    trial.right >= MIN_RIGHT
        && trial.took * trial.search.most_of_refresh() * 100 <= refresh * percent
}

/// The search to use: of those that find the known motion and are fast enough what `method` asks for, then
/// the one at the largest size, then the fastest. One that `method` does not want
/// ([`Method::wants`]) stands in where none it wants fits: that has to be said. None: frame generation
/// stays off and says so.
pub fn choose(trials: &[Trial], refresh: Duration, method: Method) -> Option<Trial> {
    trials
        .iter()
        .filter(|t| fits(t, refresh, method))
        .min_by_key(|t| {
            let size = std::cmp::Reverse(t.size.0 * t.size.1);
            (!method.wants(t.search), size, t.took)
        })
        .copied()
}

/// Tries the searches at each of `sizes` ([`search_sizes`]) until one that `method` wants is right and
/// fast enough, or only another one can be ([`choose`]). `try_at` tries all there are at a size, also
/// those `method` does not want: one of them may have to stand in. None right at a size: a smaller one is
/// no help.
pub fn try_sizes<E>(
    sizes: &[(u32, u32)],
    refresh: Duration,
    method: Method,
    mut try_at: impl FnMut((u32, u32)) -> Result<Vec<Trial>, E>,
) -> Result<Vec<Trial>, E> {
    let mut all = Vec::new();
    for &size in sizes {
        let trials = try_at(size)?;
        let right = |wanted: bool| {
            let mut those = trials.iter().filter(|t| method.wants(t.search) == wanted);
            those.any(|t| t.right >= MIN_RIGHT)
        };
        let (wanted, other) = (right(true), right(false));
        all.extend(trials);
        let chosen = choose(&all, refresh, method);
        let done = chosen.is_some_and(|t| method.wants(t.search) || !wanted);
        if done || !(wanted || other) {
            break;
        }
    }
    Ok(all)
}

/// The size a picture is searched at, both edges even.
pub fn search_size(width: u32, height: u32) -> (u32, u32) {
    let (mut w, mut h) = (width, height);
    while w.max(h) > MAX_SEARCH_EDGE {
        (w, h) = (w / 2, h / 2);
    }
    ((w & !1).max(2), (h & !1).max(2))
}

/// The size a picture is searched at with no edge longer than `edge`, both edges even.
pub fn search_size_within(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let (w, h) = search_size(width, height);
    let longest = w.max(h);
    if longest <= edge {
        return (w, h);
    }
    let scaled = |side: u32| (((side * edge + longest / 2) / longest) & !1).max(2);
    (scaled(w), scaled(h))
}

/// The sizes a picture may be searched at, [`search_size`] first, then smaller ones for a graphics chip
/// that is too slow for it. Scored on five games, 960x540 in place of 1920x1080 costs the predicted
/// pictures little (`docs/designs/42-frame-generation.md`).
pub fn search_sizes(width: u32, height: u32) -> Vec<(u32, u32)> {
    let first = search_size(width, height);
    let mut sizes = vec![first];
    for edge in SMALLER_SEARCH_EDGES {
        // Nearly the same size would take nearly the same time.
        if edge * 10 <= first.0.max(first.1) * 9 {
            sizes.push(search_size_within(width, height, edge));
        }
    }
    sizes
}

/// How far past the newest picture a refresh lies, in picture periods: 0 draws it as it came.
/// `since` runs from the newest picture's own refresh to the one being drawn for.
pub fn phase(since: Duration, period: Duration) -> f32 {
    if period.is_zero() {
        return 0.0;
    }
    let phase = since.as_secs_f32() / period.as_secs_f32();
    if phase < MIN_PHASE {
        0.0
    } else {
        phase.min(MAX_PHASE)
    }
}

/// Whether the screen has refreshes to fill: at least three for every two pictures.
pub fn worth_it(stream_fps: f32, refresh_hz: f32) -> bool {
    stream_fps > 0.0 && refresh_hz >= stream_fps * 1.45
}

pub const TEST_WIDTH: usize = 640;
pub const TEST_HEIGHT: usize = 384;
/// The share of blocks a search has to get right.
pub const MIN_RIGHT: f32 = 0.85;
/// How far off a right vector may be, in pixels.
pub const TOLERANCE: f32 = 1.0;

/// The motion of the test pictures at a pixel of the newest one: the picture turns, and two
/// things move on their own.
pub fn test_motion(x: usize, y: usize) -> Vector {
    match (x, y) {
        (64..=255, 96..=287) => [-14.5, 5.0],
        (368..=559, 96..=287) => [24.0, -8.0],
        _ => [6.0, -2.0],
    }
}

/// Smooth noise, the same on every device: detail of 32, 13 and 5 pixels.
fn texture(x: f32, y: f32) -> f32 {
    let at = |x: i32, y: i32, seed: u32| {
        let mut h =
            (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed;
        h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
        h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
        ((h ^ (h >> 15)) & 0xFFFF) as f32 / 65535.0
    };
    [(32.0, 0.4, 1), (13.0, 0.35, 2), (5.0, 0.25, 3)]
        .iter()
        .map(|&(size, weight, seed)| {
            let (x, y) = (x / size, y / size);
            let (ix, iy) = (x.floor(), y.floor());
            let ease = |t: f32| t * t * (3.0 - 2.0 * t);
            let (fx, fy) = (ease(x - ix), ease(y - iy));
            let (ix, iy) = (ix as i32, iy as i32);
            let top = at(ix, iy, seed) * (1.0 - fx) + at(ix + 1, iy, seed) * fx;
            let bottom = at(ix, iy + 1, seed) * (1.0 - fx) + at(ix + 1, iy + 1, seed) * fx;
            weight * (top * (1.0 - fy) + bottom * fy)
        })
        .sum()
}

/// The previous and the newest test picture, [`TEST_WIDTH`] x [`TEST_HEIGHT`], one byte of luma
/// a pixel.
pub fn test_pictures() -> (Vec<u8>, Vec<u8>) {
    let byte = |v: f32| (16.0 + v * 219.0).round() as u8;
    let mut previous = Vec::with_capacity(TEST_WIDTH * TEST_HEIGHT);
    let mut newest = Vec::with_capacity(TEST_WIDTH * TEST_HEIGHT);
    for y in 0..TEST_HEIGHT {
        for x in 0..TEST_WIDTH {
            // Each thing has its own part of the noise, so none matches another.
            let look =
                |px: f32, py: f32, v: Vector| texture(px + v[0] * 1000.0, py + v[1] * 1000.0);
            let v = test_motion(x, y);
            newest.push(byte(look(x as f32 - v[0], y as f32 - v[1], v)));
            // In the previous picture a thing is where its motion has not taken it yet.
            let own = [[-14.5, 5.0], [24.0, -8.0]].into_iter().find(|v: &Vector| {
                let (nx, ny) = (x as f32 + v[0], y as f32 + v[1]);
                nx >= 0.0 && ny >= 0.0 && test_motion(nx as usize, ny as usize) == *v
            });
            previous.push(byte(look(x as f32, y as f32, own.unwrap_or([6.0, -2.0]))));
        }
    }
    (previous, newest)
}

/// The share of right vectors in a search's answer to [`test_pictures`], `columns` a row, for
/// blocks of `block` pixels. Blocks at an edge of the picture or of a moving thing don't count.
pub fn score(vectors: &[Vector], columns: usize, block: usize) -> f32 {
    if columns == 0 || block == 0 {
        return 0.0;
    }
    let margin = block.max(BLOCK) + 24;
    let (mut right, mut all) = (0u32, 0u32);
    for by in 0..TEST_HEIGHT / block {
        for bx in 0..TEST_WIDTH / block {
            let (left, top) = (bx * block, by * block);
            if left < margin
                || top < margin
                || left + block + margin > TEST_WIDTH
                || top + block + margin > TEST_HEIGHT
            {
                continue;
            }
            let v = test_motion(left, top);
            let (end_x, end_y) = (left + block + margin - 1, top + block + margin - 1);
            let inside = [
                (left - margin, top - margin),
                (end_x, top - margin),
                (left - margin, end_y),
                (end_x, end_y),
            ]
            .iter()
            .all(|&(x, y)| test_motion(x, y) == v);
            if !inside {
                continue;
            }
            all += 1;
            let found = if bx < columns {
                vectors.get(by * columns + bx)
            } else {
                None
            };
            right += u32::from(found.is_some_and(|f| {
                (f[0] - v[0]).abs() <= TOLERANCE && (f[1] - v[1]).abs() <= TOLERANCE
            }));
        }
    }
    if all == 0 {
        0.0
    } else {
        right as f32 / all as f32
    }
}

/// The size the test pictures are searched at to try `size` for a stream whose first [`search_sizes`] is
/// `first`: made smaller like the stream's own.
pub fn test_size(size: (u32, u32), first: (u32, u32)) -> (u32, u32) {
    let scaled = |test: usize, side: u32, whole: u32| {
        let whole = whole.max(1);
        (((test as u32 * side + whole / 2) / whole) & !1).clamp(2, test as u32)
    };
    (
        scaled(TEST_WIDTH, size.0, first.0),
        scaled(TEST_HEIGHT, size.1, first.1),
    )
}

/// [`score`] for test pictures searched at `size` ([`test_size`]) with blocks of [`BLOCK`], a row
/// `size.0.div_ceil(BLOCK)` long.
pub fn score_at(vectors: &[Vector], size: (u32, u32)) -> f32 {
    let scale = [
        TEST_WIDTH as f32 / size.0.max(1) as f32,
        TEST_HEIGHT as f32 / size.1.max(1) as f32,
    ];
    let vectors: Vec<Vector> = (vectors.iter())
        .map(|v| [v[0] * scale[0], v[1] * scale[1]])
        .collect();
    let block = (BLOCK as f32 * scale[0]).round() as usize;
    score(&vectors, (size.0 as usize).div_ceil(BLOCK), block)
}

/// Whether a search found the motion of [`test_pictures`].
pub fn passes(vectors: &[Vector], columns: usize, block: usize) -> bool {
    score(vectors, columns, block) >= MIN_RIGHT
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every whole-pixel shift up to 28, the plainest search there is.
    fn full_search(block: usize) -> (Vec<Vector>, usize) {
        let (previous, newest) = test_pictures();
        let (columns, rows) = (TEST_WIDTH / block, TEST_HEIGHT / block);
        let mut out = Vec::new();
        for by in 0..rows {
            for bx in 0..columns {
                let mut best = (u32::MAX, [0.0, 0.0]);
                for vy in -12i32..=12 {
                    for vx in -28i32..=28 {
                        let mut sum = 0u32;
                        for y in (by * block..(by + 1) * block).step_by(2) {
                            for x in (bx * block..(bx + 1) * block).step_by(2) {
                                let px = (x as i32 - vx).clamp(0, TEST_WIDTH as i32 - 1) as usize;
                                let py = (y as i32 - vy).clamp(0, TEST_HEIGHT as i32 - 1) as usize;
                                sum += u32::from(
                                    newest[y * TEST_WIDTH + x]
                                        .abs_diff(previous[py * TEST_WIDTH + px]),
                                );
                            }
                        }
                        if sum < best.0 {
                            best = (sum, [vx as f32, vy as f32]);
                        }
                    }
                }
                out.push(best.1);
            }
        }
        (out, columns)
    }

    #[test]
    fn a_real_search_passes_and_wrong_ones_do_not() {
        let (found, columns) = full_search(BLOCK);
        assert!(
            score(&found, columns, BLOCK) > 0.95,
            "{}",
            score(&found, columns, BLOCK)
        );
        let mirrored: Vec<_> = found.iter().map(|v| [-v[0], -v[1]]).collect();
        assert!(!passes(&mirrored, columns, BLOCK), "the wrong way round");
        let halved: Vec<_> = found.iter().map(|v| [v[0] / 2.0, v[1] / 2.0]).collect();
        assert!(!passes(&halved, columns, BLOCK), "the wrong unit");
        assert!(
            !passes(&vec![[0.0; 2]; found.len()], columns, BLOCK),
            "nothing found"
        );
        assert!(
            !passes(&vec![[6.0, -2.0]; found.len()], columns, BLOCK),
            "only the camera"
        );
        assert!(
            !passes(&[], columns, BLOCK) && !passes(&found, 0, BLOCK),
            "no answer"
        );
    }

    #[test]
    fn smaller_blocks_are_scored_as_well() {
        let (found, columns) = full_search(8);
        assert!(passes(&found, columns, 8), "{}", score(&found, columns, 8));
    }

    #[test]
    fn the_fastest_search_that_is_right_wins() {
        let ms = Duration::from_micros;
        let trial = |search, right, took| Trial {
            search,
            size: (1920, 1080),
            right,
            took: ms(took),
        };
        let refresh = ms(8333);
        let trials = [
            trial(Search::Qualcomm, 0.4, 300),
            trial(Search::Shader, 0.95, 1500),
            trial(Search::Direct3D12, 0.9, 900),
        ];
        assert_eq!(choose(&trials, refresh, Method::Automatic), Some(trials[2]));
        assert_eq!(
            choose(&trials[..1], refresh, Method::Automatic),
            None,
            "wrong"
        );
        assert_eq!(choose(&[], refresh, Method::Automatic), None);
        // A quarter of this refresh is 2083 us, and 80 % of that 1666.
        let fits = |us, method| fits(&trial(Search::Shader, 0.95, us), refresh, method);
        assert!(fits(1666, Method::Automatic) && !fits(1667, Method::Automatic));
        assert!(fits(2083, Method::Own) && !fits(2084, Method::Own));
        assert!(!fits(1667, Method::Chip), "it stands in, with the margin");
    }

    #[test]
    fn qualcomm_wall_clock_probe_allows_live_stream_headroom_while_rejecting_slow_gpus() {
        let us = Duration::from_micros;
        let trial = |search, took| Trial {
            search,
            size: (960, 864),
            right: 1.0,
            took: us(took),
        };
        let refresh_120 = us(8_333);
        // Fold 7 measured 1.73 ms wall-clock during a live PyroWave stream while steady-state
        // settled at ~2.11 ms vs a 5.83 ms CostGuard budget. Automatic and Own stand-in both accept
        // up to 80 % of a third of the refresh (2222 us at 120 Hz); Chip by hand takes up to a third
        // (2777 us), still well under CostGuard.
        for method in Method::ALL {
            assert!(
                fits(&trial(Search::Qualcomm, 1_730), refresh_120, method),
                "1.73 ms Qualcomm probe should fit under {method:?}"
            );
        }
        assert!(fits(
            &trial(Search::Qualcomm, 2_222),
            refresh_120,
            Method::Automatic
        ));
        assert!(!fits(
            &trial(Search::Qualcomm, 2_223),
            refresh_120,
            Method::Automatic
        ));
        assert!(fits(
            &trial(Search::Qualcomm, 2_222),
            refresh_120,
            Method::Own
        ));
        assert!(!fits(
            &trial(Search::Qualcomm, 2_223),
            refresh_120,
            Method::Own
        ));
        assert!(fits(
            &trial(Search::Qualcomm, 2_777),
            refresh_120,
            Method::Chip
        ));
        assert!(
            !fits(&trial(Search::Qualcomm, 2_778), refresh_120, Method::Chip),
            "slow GPU must still be rejected"
        );
        // At 240 Hz (4167 us refresh, 2083 us CostGuard budget), Qualcomm stays well below CostGuard.
        let refresh_240 = us(4_167);
        assert!(fits(
            &trial(Search::Qualcomm, 1_111),
            refresh_240,
            Method::Automatic
        ));
        assert!(!fits(
            &trial(Search::Qualcomm, 1_112),
            refresh_240,
            Method::Automatic
        ));
        assert!(fits(
            &trial(Search::Qualcomm, 1_389),
            refresh_240,
            Method::Chip
        ));
        assert!(!fits(
            &trial(Search::Qualcomm, 1_390),
            refresh_240,
            Method::Chip
        ));
        // Shader search keeps its stricter quarter-of-refresh idle-clock ceiling.
        assert!(!fits(
            &trial(Search::Shader, 1_730),
            refresh_120,
            Method::Automatic
        ));
    }

    #[test]
    fn what_was_asked_for_comes_first_and_the_other_stands_in() {
        let refresh = Duration::from_micros(8333);
        let trial = |search, size, took| Trial {
            search,
            size,
            right: 1.0,
            took: Duration::from_micros(took),
        };
        let [full, middle] = [(1920, 1080), (1280, 720)];
        let ours = trial(Search::Shader, full, 1500);
        let slow = trial(Search::Direct3D12, full, 2900);
        let small = trial(Search::Direct3D12, middle, 1900);
        let all = [ours, slow, small];
        assert_eq!(choose(&all, refresh, Method::Automatic), Some(ours));
        assert_eq!(choose(&all, refresh, Method::Own), Some(ours));
        assert_eq!(choose(&all, refresh, Method::Chip), Some(small));
        assert_eq!(choose(&all[..2], refresh, Method::Chip), Some(ours));
        assert_eq!(choose(&all[1..2], refresh, Method::Own), None);

        let tried = |method, chip: bool| {
            let sizes = search_sizes(1920, 1080);
            let mut asked = Vec::new();
            let trials = try_sizes(&sizes, refresh, method, |size| {
                asked.push(size);
                let there = all.iter().filter(|t| t.size == size);
                Ok::<_, ()>(
                    there
                        .filter(|t| chip || t.search == Search::Shader)
                        .copied()
                        .collect(),
                )
            })
            .unwrap();
            (asked.len(), choose(&trials, refresh, method))
        };
        assert_eq!(tried(Method::Automatic, true), (1, Some(ours)));
        assert_eq!(tried(Method::Chip, true), (2, Some(small)));
        assert_eq!(tried(Method::Chip, false), (1, Some(ours)), "none here");
    }

    #[test]
    fn two_searches_are_tried_only_for_the_chips_own() {
        let tried = |search| Method::ALL.into_iter().filter(move |m| m.tries(search));
        for by_hand in [Search::NvidiaOpticalFlow, Search::VideoToolbox] {
            assert!(tried(by_hand).eq([Method::Chip]), "{by_hand:?}");
        }
        for search in [Search::Direct3D12, Search::Qualcomm, Search::Shader] {
            assert!(tried(search).eq(Method::ALL), "{search:?}");
        }
    }

    #[test]
    fn the_methods_are_stored_by_name() {
        for method in Method::ALL {
            assert_eq!(Method::from_name(method.name()), Some(method));
        }
        assert_eq!(Method::from_name("off"), None);
    }

    type Size = (u32, u32);

    /// Tries a shader that takes `us` at the first size and as much less as there are fewer pixels.
    fn sizes_tried(us: u64, hz: u64, right: f32) -> (Vec<Size>, Option<Size>) {
        let refresh = Duration::from_micros(1_000_000 / hz);
        let sizes = search_sizes(1920, 1080);
        let trials = try_sizes(&sizes, refresh, Method::Automatic, |size| {
            Ok::<_, ()>(vec![Trial {
                search: Search::Shader,
                size,
                right,
                took: Duration::from_micros(
                    us * u64::from(size.0 * size.1) / u64::from(sizes[0].0 * sizes[0].1),
                ),
            }])
        })
        .unwrap();
        (
            trials.iter().map(|t| t.size).collect(),
            choose(&trials, refresh, Method::Automatic).map(|t| t.size),
        )
    }

    #[test]
    fn a_slow_graphics_chip_searches_a_smaller_picture() {
        let [full, middle, small] = [(1920, 1080), (1280, 720), (960, 540)];
        assert_eq!(sizes_tried(1_500, 120, 0.95), (vec![full], Some(full)));
        assert_eq!(
            sizes_tried(3_600, 120, 0.95),
            (vec![full, middle], Some(middle))
        );
        // Under the stream's limit at both, but without the margin.
        for us in [1_700, 2_080, 4_100] {
            assert_ne!(sizes_tried(us, 120, 0.95).1, Some(full), "{us}");
        }
        assert_eq!(
            sizes_tried(4_100, 120, 0.95),
            (vec![full, middle, small], Some(small))
        );
        assert_eq!(sizes_tried(4_100, 60, 0.95).1, Some(middle));
        assert_eq!(
            sizes_tried(9_000, 120, 0.95),
            (vec![full, middle, small], None),
            "none fits"
        );
        assert_eq!(sizes_tried(1_500, 120, 0.5), (vec![full], None), "wrong");
        assert_eq!(
            sizes_tried(4_100, 120, 0.5),
            (vec![full], None),
            "a smaller size does not make it right"
        );
    }

    #[test]
    fn the_known_motion_is_scored_at_a_smaller_size() {
        let (found, columns) = full_search(BLOCK);
        assert_eq!(score_at(&found, (640, 384)), score(&found, columns, BLOCK));
        for size in [(1280, 720), (960, 540)] {
            let test = test_size(size, (1920, 1080));
            let scale = [
                TEST_WIDTH as f32 / test.0 as f32,
                TEST_HEIGHT as f32 / test.1 as f32,
            ];
            let mut vectors = Vec::new();
            for y in (0..test.1 as usize).step_by(BLOCK) {
                for x in (0..test.0 as usize).step_by(BLOCK) {
                    let at = |p: usize, scale: f32| ((p + 8) as f32 * scale) as usize;
                    let v = test_motion(at(x, scale[0]), at(y, scale[1]));
                    vectors.push([v[0] / scale[0], v[1] / scale[1]]);
                }
            }
            assert_eq!(score_at(&vectors, test), 1.0, "{size:?}");
            let unscaled: Vec<_> = (vectors.iter())
                .map(|v| [v[0] * scale[0], v[1] * scale[1]])
                .collect();
            assert!(score_at(&unscaled, test) < MIN_RIGHT, "{size:?}");
        }
    }

    #[test]
    fn a_picture_moves_on_until_the_next_is_due() {
        let period = Duration::from_micros(16_667);
        assert_eq!(phase(Duration::ZERO, period), 0.0);
        assert_eq!(phase(Duration::from_micros(500), period), 0.0);
        assert!((phase(Duration::from_micros(8_333), period) - 0.5).abs() < 0.01);
        assert_eq!(phase(Duration::from_millis(80), period), MAX_PHASE);
        assert_eq!(phase(Duration::from_millis(80), Duration::ZERO), 0.0);
    }

    #[test]
    fn sizes_and_rates() {
        assert_eq!(search_size(1920, 1080), (1920, 1080));
        assert_eq!(search_size(3840, 2160), (1920, 1080));
        assert_eq!(search_size(5120, 1440), (1280, 360));
        assert_eq!(search_size(1080, 2400), (540, 1200));
        let hd = vec![(1920, 1080), (1280, 720), (960, 540)];
        assert_eq!(search_sizes(1920, 1080), hd);
        assert_eq!(search_sizes(3840, 2160), hd);
        assert_eq!(search_sizes(1280, 720), hd[1..]);
        assert_eq!(search_sizes(5120, 1440), [(1280, 360), (960, 270)]);
        assert_eq!(search_sizes(1080, 2400), [(540, 1200), (432, 960)]);
        assert_eq!(search_sizes(960, 540), [(960, 540)]);
        assert_eq!(test_size((1280, 720), (1920, 1080)), (426, 256));
        assert_eq!(test_size((1920, 1080), (1920, 1080)), (640, 384));
        assert!(worth_it(60.0, 120.0) && worth_it(40.0, 60.0) && worth_it(60.0, 90.0));
        assert!(!worth_it(60.0, 60.0) && !worth_it(120.0, 144.0) && !worth_it(0.0, 60.0));
    }
}
