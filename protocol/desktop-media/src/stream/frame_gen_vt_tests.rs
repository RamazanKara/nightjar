//! Tests of the VideoToolbox search: how its answers are read, on every system, and the search itself
//! on a Mac.

use super::*;
use nightjar_core::frame_gen::{TEST_HEIGHT, TEST_WIDTH, test_pictures};

const COLUMNS: usize = TEST_WIDTH / BLOCK;
const ROWS: usize = TEST_HEIGHT / BLOCK;

/// The right vectors for the test pictures, by the plainest search there is.
fn found() -> Vec<Vector> {
    let (previous, newest) = test_pictures();
    let at = |picture: &[u8], x: i32, y: i32| {
        let (x, y) = (
            x.clamp(0, TEST_WIDTH as i32 - 1) as usize,
            y.clamp(0, TEST_HEIGHT as i32 - 1) as usize,
        );
        picture[y * TEST_WIDTH + x]
    };
    let mut out = Vec::new();
    for by in 0..ROWS as i32 {
        for bx in 0..COLUMNS as i32 {
            // The three motions are known; which one a block has is what is looked for.
            let best = [[6, -2], [-14, 5], [24, -8]]
                .into_iter()
                .min_by_key(|v| {
                    (0..256)
                        .map(|i| {
                            let (x, y) = (bx * 16 + i % 16, by * 16 + i / 16);
                            u32::from(at(&newest, x, y).abs_diff(at(&previous, x - v[0], y - v[1])))
                        })
                        .sum::<u32>()
                })
                .unwrap();
            out.push([best[0] as f32, best[1] as f32]);
        }
    }
    out
}

fn raw(format: u32, bytes: &[u8], row_bytes: usize, width: usize, height: usize) -> Raw<'_> {
    Raw {
        format,
        bytes,
        row_bytes,
        width,
        height,
    }
}

#[test]
fn every_format_of_two_numbers_is_read_and_others_are_refused() {
    let halves: Vec<u8> = [0x3C00u16, 0xC100, 0x0000, 0x3555]
        .iter()
        .flat_map(|h| h.to_ne_bytes())
        .collect();
    let read = numbers(&raw(HALVES, &halves, 8, 2, 1)).unwrap();
    assert_eq!(read[0], [1.0, -2.5]);
    assert!(read[1][0] == 0.0 && (read[1][1] - 1.0 / 3.0).abs() < 1e-3);

    let floats: Vec<u8> = [6.5f32, -2.0]
        .iter()
        .flat_map(|f| f.to_ne_bytes())
        .collect();
    assert_eq!(
        numbers(&raw(FLOATS, &floats, 8, 1, 1)),
        Some(vec![[6.5, -2.0]])
    );
    let shorts: Vec<u8> = [-58i16, 20].iter().flat_map(|s| s.to_ne_bytes()).collect();
    assert_eq!(
        numbers(&raw(SHORTS, &shorts, 4, 1, 1)),
        Some(vec![[-58.0, 20.0]])
    );
    assert_eq!(
        numbers(&raw(BYTES, &[0xFA, 2], 2, 1, 1)),
        Some(vec![[-6.0, 2.0]])
    );
    let bgra = u32::from_be_bytes(*b"BGRA");
    assert_eq!(numbers(&raw(bgra, &[0; 4], 4, 1, 1)), None);
    assert_eq!(format_name(HALVES), "2C0h");
    assert_eq!(format_name(32), "????".replace("????", "??? "));
}

#[test]
fn rows_longer_than_their_numbers_are_skipped_to_the_next_and_short_pictures_refused() {
    let bytes = [1u8, 2, 99, 99, 3, 4];
    assert_eq!(
        numbers(&raw(BYTES, &bytes, 4, 1, 2)),
        Some(vec![[1.0, 2.0], [3.0, 4.0]])
    );
    assert_eq!(numbers(&raw(BYTES, &bytes, 4, 1, 3)), None, "a row short");
    assert_eq!(numbers(&raw(BYTES, &bytes, 1, 1, 2)), None, "rows overlap");
    assert_eq!(numbers(&raw(BYTES, &bytes, 4, 0, 1)), None, "no blocks");
}

#[test]
fn halves_are_read_as_the_numbers_they_are() {
    for (bits, value) in [
        (0x3C00u16, 1.0f32),
        (0xC100, -2.5),
        (0x4A00, 12.0),
        (0x0400, 2f32.powi(-14)),
        (0x7BFF, 65_504.0),
        (0x0001, 2f32.powi(-24)),
        (0x8000, 0.0),
    ] {
        assert_eq!(half(bits), value, "{bits:#x}");
    }
    assert!(half(0x7C00).is_infinite() && half(0x7E00).is_nan());
}

/// 40 x 24 pixels, which is two and a half blocks by one and a half.
#[test]
fn a_block_has_the_middle_of_its_vectors() {
    let fine: Vec<[f32; 2]> = (0..6 * 10)
        .map(|i| match (i % 10, i / 10) {
            // A few that found something else.
            (1, 0..=3) => [-90.0, 70.0],
            (0..=3, _) => [6.0, -2.0],
            (4..=7, _) => [-14.0, 5.0],
            _ => [24.0, -8.0],
        })
        .collect();
    let row = [[6.0, -2.0], [-14.0, 5.0], [24.0, -8.0]];
    assert_eq!(by_block(&fine, 10), ([row, row].concat(), 3));
    // Half of a block each: one of the two motions, never a third.
    let halves: Vec<_> = (0..16)
        .map(|i| [[6.0, -2.0], [-14.0, 5.0]][i / 8])
        .collect();
    let (one, _) = by_block(&halves, 4);
    assert!(halves.contains(&one[0]), "{one:?}");
    assert_eq!(by_block(&[], 0), (Vec::new(), 0));
}

#[test]
fn a_block_without_an_answer_stands_still() {
    let bytes: Vec<u8> = [f32::NAN, 1.0]
        .iter()
        .flat_map(|f| f.to_ne_bytes())
        .collect();
    assert_eq!(numbers(&raw(FLOATS, &bytes, 8, 1, 1)), Some(vec![[0.0; 2]]));
}

#[test]
fn the_test_pictures_tell_the_unit_and_the_sign() {
    let truth = found();
    let whole = (1920, 1088);
    for told in readings(whole.0, whole.1) {
        // The system's numbers, were this what they mean.
        let numbers: Vec<[f32; 2]> = truth
            .iter()
            .map(|v| [v[0] / told.pixels[0], v[1] / told.pixels[1]])
            .collect();
        let (read, right) = reading(&numbers, COLUMNS, whole.0, whole.1).unwrap();
        assert_eq!(read, told);
        assert!(right > 0.95, "{told}: {right}");
    }
}

#[test]
fn wrong_motion_has_no_meaning_that_passes() {
    let truth = found();
    // Down is up, right is right.
    let mirrored: Vec<_> = truth.iter().map(|v| [v[0], -v[1]]).collect();
    assert!(reading(&mirrored, COLUMNS, TEST_WIDTH, TEST_HEIGHT).is_err());
    let still = vec![[0.0; 2]; truth.len()];
    assert!(reading(&still, COLUMNS, TEST_WIDTH, TEST_HEIGHT).is_err());
    assert!(reading(&[], COLUMNS, TEST_WIDTH, TEST_HEIGHT).is_err());
}

#[test]
fn a_grid_without_the_part_block_at_the_edge_is_filled_from_beside_it() {
    let reading = Reading {
        pixels: [-0.25; 2],
        name: "quarter pixels",
    };
    let found = [[4.0, 8.0], [-4.0, 0.0]];
    assert_eq!(
        on_grid(&found, (2, 1), (3, 2), reading),
        [
            [-1.0, -2.0],
            [1.0, 0.0],
            [1.0, 0.0],
            [-1.0, -2.0],
            [1.0, 0.0],
            [1.0, 0.0]
        ]
    );
    // An answer shorter than it says moves nothing.
    assert_eq!(on_grid(&found, (2, 2), (1, 1), reading), [[0.0; 2]]);
}

/// The system promises an answer to each search. Without one the search in use would stay busy for the rest
/// of the stream, and nothing would be generated any more.
#[test]
fn a_search_that_never_answers_is_given_up_and_its_late_answer_ignored() {
    let begun = Instant::now();
    let ms = |ms: u64| begun + Duration::from_millis(ms);
    let mut asked = Asked::default();
    assert!(
        !asked.stuck(ms(0)) && !asked.answered(0),
        "none was asked for"
    );

    // Answers in time, over and over: never stuck, however long the stream goes on.
    for n in 0..200 {
        let turn = asked.begins(ms(n * 16));
        assert!(!asked.stuck(ms(n * 16 + 8)));
        assert!(asked.answered(turn));
        assert!(!asked.answered(turn), "once");
    }

    // One that does not answer.
    let start = 10_000;
    let lost = asked.begins(ms(start));
    let mut looks = (1..).map(|n| start + n * 16);
    let gone = looks.find(|&at| asked.stuck(ms(at))).unwrap();
    assert!((start + 500..start + 520).contains(&gone), "{gone}");
    assert!(!asked.stuck(ms(gone + 1_000)), "said once");
    // The next search has begun when the answer comes after all.
    let next = asked.begins(ms(gone + 16));
    assert!(!asked.answered(lost));
    assert!(asked.answered(next), "and is not touched by it");

    // The app was put to sleep in the middle of a search: that is no wait.
    let turn = asked.begins(ms(20_000));
    assert!(!asked.stuck(ms(80_000)));
    assert!(asked.answered(turn));
}

#[test]
fn the_network_selects_the_upper_middle_for_every_binary_input() {
    for mask in 0..=u16::MAX {
        let values = std::array::from_fn(|i| f32::from((mask >> i) & 1));
        assert_eq!(
            middle_of_16(values),
            if mask.count_ones() >= 8 { 1.0 } else { 0.0 }
        );
    }
}

#[test]
fn the_same_vector_wins_even_with_ties_and_signed_zero() {
    let mut seed = 113u32;
    for _ in 0..4096 {
        let block: [[f32; 2]; 16] = std::array::from_fn(|_| {
            std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                match seed >> 28 {
                    0 => -0.0,
                    1 => 0.0,
                    n => (n as f32 - 9.0) * 0.25,
                }
            })
        });
        let [x, y] = [0, 1].map(|axis| {
            let mut values = block.map(|v| v[axis]);
            values.sort_unstable_by(f32::total_cmp);
            values[8]
        });
        let distance = |v: &[f32; 2]| (v[0] - x).abs() + (v[1] - y).abs();
        let wanted = block
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .unwrap();
        assert_eq!(
            by_block(&block, 4).0[0].map(f32::to_bits),
            wanted.map(f32::to_bits)
        );
    }
}
