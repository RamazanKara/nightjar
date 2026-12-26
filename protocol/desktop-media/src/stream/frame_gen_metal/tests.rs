//! Tests of which passes run on what, on every system. The passes themselves run in `native_tests.rs`.

use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

fn table(plan: &Plan) -> std::collections::HashMap<i32, Texture> {
    plan.textures()
        .into_iter()
        .map(|t| (t.index as i32, t))
        .collect()
}

fn pair(last: bool) -> Pair {
    Pair {
        lumas: [2, 1, 0, 3],
        filled: 1,
        last,
    }
}

fn everything(plan: &Plan) -> Vec<Pass> {
    let mut passes = plan.luma(2, true);
    passes.extend(plan.search(&pair(true)));
    passes.extend(plan.check(&pair(true), 1, Some(0), true));
    passes.extend(plan.check(&pair(false), 0, None, true));
    passes.push(plan.fetch_found());
    passes
}

/// With the first sampler alone the picture before was read unfiltered and never at a smaller level, and
/// only the tests on a Mac could see it.
#[test]
fn the_list_sets_a_sampler_for_every_texture() {
    let native = include_str!("../frame_gen_metal.m");
    let inputs = everything(&Plan::new(1920, 1080))[0].inputs.len();
    let define = format!("#define NJ_FG_INPUTS {inputs}");
    assert!(native.lines().any(|line| line == define));
    let at = native.find("setSamplerState:s->linear atIndex:k").unwrap();
    let before = native[..at].trim_end_matches("[e ").trim_end();
    assert!(before.ends_with("for (NSUInteger k = 0; k < NJ_FG_INPUTS; k++) {"));
}

/// Every shader's textures are numbered in its Metal source as the engine numbers a pass's.
#[test]
fn passes_bind_what_their_shaders_read() {
    let plan = Plan::new(1920, 1080);
    let mut passes = everything(&plan);
    passes.extend(plan.moved(0, 0.5, [(1920, 1080), (960, 540)]));
    let mut seen = HashSet::new();
    for pass in passes.iter().filter(|p| p.pipeline >= 0) {
        let (shader, source) = SHADERS[pass.pipeline as usize];
        let reads = pass.inputs.iter().take_while(|i| **i >= 0).count();
        assert!(
            source.contains(&format!("access::write> result [[texture({reads})]]")),
            "{shader:?}"
        );
        assert_eq!(
            source.matches("texture2d<float> ").count(),
            reads,
            "{shader:?}"
        );
        // The list sets one for every texture a pass may read, and a shader samples none without.
        let samplers = source.matches("[[sampler(").count();
        assert!(samplers <= pass.inputs.len(), "{shader:?}");
        for k in 0..samplers {
            assert!(source.contains(&format!("[[sampler({k})]]")), "{shader:?}");
        }
        let name = format!("{shader:?}").to_lowercase();
        assert!(source.contains(&format!("kernel void nightjar_frame_gen_{name}(")));
        seen.insert(pass.pipeline);
    }
    assert_eq!(seen.len(), SHADERS.len(), "a shader is never used");
}

/// The digest in the first line of the two shaders made here is that of what they were made from.
#[test]
fn the_plane_shaders_are_up_to_date() {
    let source = [
        include_str!("../../frame_gen_planes.hlsl"),
        include_str!("../../frame_gen/draw.hlsl"),
    ]
    .concat()
    .replace("\r\n", "\n");
    let digest: String = Sha256::digest(source.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    for (shader, metal) in &SHADERS[..2] {
        assert!(
            metal.lines().next().unwrap().contains(&digest),
            "{shader:?} is stale: run `python3 desktop-media/src/metal/generate.py <spirv-cross>` from protocol/"
        );
    }
}

#[test]
fn the_shaders_are_numbered_as_they_are_compiled() {
    for (at, (shader, _)) in SHADERS.iter().enumerate() {
        assert_eq!(*shader as usize, at, "{shader:?}");
    }
}

#[test]
fn every_pass_finds_its_textures_and_covers_its_output() {
    for (width, height) in [(1920, 1080), (3840, 2160), (640, 360), (2868, 1320)] {
        let plan = Plan::new(width, height);
        let table = table(&plan);
        assert!(
            table.keys().all(|k| *k < READ),
            "the planes' entries stay free"
        );
        for pass in everything(&plan) {
            for input in pass.inputs.into_iter().filter(|i| *i >= 0) {
                assert!(table.contains_key(&input) || input == READ, "{pass:?}");
                assert_ne!(input, pass.output, "a pass reads what it writes: {pass:?}");
            }
            let size = if pass.output == WRITE {
                plan.size
            } else {
                table[&pass.output].size
            };
            let covered = match pass.pipeline {
                p if p == Shader::Cells as i32 => (size.0.div_ceil(2), size.1.div_ceil(2)),
                // A coarser pass writes the top left texels only, one for each of its larger blocks.
                p if p == Shader::Search as i32 && pass.constants[2] > 0 => {
                    let block = 8 << pass.constants[2];
                    let (columns, rows) =
                        (plan.size.0.div_ceil(block), plan.size.1.div_ceil(block));
                    assert!(columns <= size.0 && rows <= size.1, "{pass:?}");
                    (columns.div_ceil(8), rows.div_ceil(8))
                }
                _ => (size.0.div_ceil(8), size.1.div_ceil(8)),
            };
            assert_eq!((pass.groups[0], pass.groups[1]), covered, "{pass:?}");
        }
    }
}

#[test]
fn a_search_goes_from_coarse_to_fine_and_starts_from_the_last_pictures_vectors() {
    let plan = Plan::new(1920, 1080);
    let passes = plan.search(&pair(true));
    assert_eq!(
        passes.iter().map(|p| p.constants[2]).collect::<Vec<_>>(),
        [4, 3, 2, 1, 0]
    );
    assert_eq!(
        passes.iter().map(|p| p.groups[0]).collect::<Vec<_>>(),
        [2, 4, 8, 15, 15]
    );
    assert_eq!(passes[4].output, FOUND);
    // Filled vectors 1 are being made, so the last ones are 0.
    assert!(passes.iter().all(|p| p.inputs[3] == FILLED));
    for two in passes.windows(2) {
        assert_eq!(two[1].inputs[2], two[0].output);
    }
    assert!(passes.iter().all(|p| p.constants[3] == LAST));
    let first = plan.search(&pair(false));
    assert!(first.iter().all(|p| p.constants[3] == 0));
}

#[test]
fn the_check_knows_the_last_picture_only_with_its_result() {
    let plan = Plan::new(1920, 1080);
    let flags = |last: bool, result| {
        plan.check(&pair(last), 1, result, false)
            .iter()
            .filter(|p| p.constants[3] == LAST)
            .map(|p| p.pipeline)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        flags(true, Some(0)),
        [Shader::Hud as i32, Shader::Gate as i32]
    );
    assert!(flags(true, None).is_empty() && flags(false, Some(0)).is_empty());
}

#[test]
fn the_check_leaves_the_camera_out_only_where_frame_warp_moves_it() {
    let plan = Plan::new(1920, 1080);
    let finish = |less| {
        let passes = plan.check(&pair(true), 0, None, less);
        *(passes.iter())
            .find(|p| p.pipeline == Shader::Finish as i32)
            .unwrap()
    };
    assert_eq!(finish(true).constants[3], LESS_CAMERA);
    assert_eq!(finish(false).constants[3], 0);
}

/// Last, so that the list's end is when it can be read; after what it reads was written.
#[test]
fn every_check_says_whether_the_picture_is_new() {
    let plan = Plan::new(1920, 1080);
    let table = table(&plan);
    let texel = table[&COMPARED];
    assert!(texel.readable && texel.bytes == 8 && texel.size == (1, 1));
    for passes in [
        plan.check(&pair(true), 1, Some(0), true),
        plan.check(&pair(false), 0, None, false),
    ] {
        let at = |shader: Shader| {
            passes
                .iter()
                .position(|p| p.pipeline == shader as i32)
                .unwrap()
        };
        let compare = passes[at(Shader::Compare)];
        assert_eq!(compare.inputs, [ERRORS, GATE, -1, -1]);
        assert_eq!((compare.output, compare.groups), (COMPARED, [1, 1]));
        assert!(at(Shader::Errors) < at(Shader::Compare));
        assert!(at(Shader::Gate) < at(Shader::Compare));
        let last = passes.last().unwrap();
        assert_eq!((last.pipeline, last.output), (FETCH, COMPARED));
    }
}

#[test]
fn a_drawn_picture_moves_both_planes_by_the_same_part_of_the_vectors() {
    let plan = Plan::new(1920, 1080);
    let planes = [(1920, 1080), (960, 540)];
    let passes = plan.moved(2, 0.5, planes);
    assert_eq!(passes.len(), 2);
    assert_eq!(passes[0].constants, passes[1].constants);
    assert_eq!(f32::from_bits(passes[0].constants[0]), 0.5);
    // 1080 lines are 67.5 blocks of 16, 135 cells of 8.
    assert_eq!(f32::from_bits(passes[0].constants[4]), 1.0);
    assert_eq!(f32::from_bits(passes[0].constants[5]), 1080.0 / 1088.0);
    assert_eq!(f32::from_bits(passes[0].constants[7]), 1.0);
    assert_eq!((passes[0].output, passes[1].output), (WRITE, WRITE + 1));
    assert_eq!(passes[1].inputs, [READ + 1, MOTION + 2, HUD + 2, -1]);
}

#[test]
fn small_streams_are_searched_at_the_test_pictures_size() {
    assert_eq!(Plan::new(320, 180).size, (640, 384));
    assert_eq!(Plan::new(1080, 2400).size, (640, 1200));
    assert_eq!(Plan::new(3840, 2160).size, (1920, 1080));
}

#[test]
fn a_slow_chip_searches_at_the_smaller_sizes_of_every_platform() {
    let sizes = |w, h| -> Vec<_> { Plan::sizes(w, h).iter().map(|p| p.size).collect() };
    let hd = [(1920, 1080), (1280, 720), (960, 540)];
    assert_eq!(sizes(1920, 1080), hd);
    assert_eq!(sizes(3840, 2160), hd);
    assert_eq!(sizes(1280, 720), hd[1..]);
    // The smaller ones would have less room than the test pictures.
    assert_eq!(sizes(5120, 1440), [(1280, 384)]);
    assert_eq!(sizes(1080, 2400), [(640, 1200)]);
    assert_eq!(sizes(640, 360), [(640, 384)]);
}

/// Vectors count in the pixels they were searched at: those of a smaller size are longer in the test
/// pictures.
#[test]
fn a_smaller_size_is_scored_on_the_same_test_pictures() {
    use nightjar_core::frame_gen::{MIN_RIGHT, test_motion};
    for (width, height) in [(1920, 1080), (2868, 1320)] {
        let all = Plan::sizes(width, height);
        assert!(all.len() > 1);
        for plan in &all {
            let scale = [
                all[0].size.0 as f32 / plan.size.0 as f32,
                all[0].size.1 as f32 / plan.size.1 as f32,
            ];
            let (columns, rows) = plan.blocks();
            let found: Vec<_> = (0..columns * rows)
                .map(|i| {
                    let at =
                        |block: usize, scale: f32| ((block * BLOCK + 8) as f32 * scale) as usize;
                    let v = test_motion(at(i % columns, scale[0]), at(i / columns, scale[1]));
                    [v[0] / scale[0], v[1] / scale[1]]
                })
                .collect();
            assert_eq!(plan.score(&found, all[0]), 1.0, "{:?}", plan.size);
            if plan != &all[0] {
                let unscaled: Vec<_> = (found.iter())
                    .map(|v| [v[0] * scale[0], v[1] * scale[1]])
                    .collect();
                assert!(plan.score(&unscaled, all[0]) < MIN_RIGHT, "{:?}", plan.size);
            }
        }
    }
}

#[test]
fn history_keeps_the_last_four_and_starts_again_after_a_gap() {
    let mut history = History::default();
    assert_eq!(history.picture(100).search, None);
    let second = history.picture(101);
    let pair = second.search.unwrap();
    assert_eq!((pair.lumas, pair.last), ([1, 0, 0, 0], false));
    let third = history.picture(103).search.unwrap();
    // The vectors before spanned one picture, these span two: nothing to go on from.
    assert_eq!((third.lumas, third.last), ([2, 1, 0, 0], false));
    assert_ne!(third.filled, pair.filled);
    assert!(!history.picture(104).search.unwrap().last);
    let fifth = history.picture(105);
    assert_eq!(fifth.slot, 0, "the oldest is written over");
    assert!(fifth.search.unwrap().last);
    let lumas = fifth.search.unwrap().lumas;
    assert_eq!(lumas, [0, 3, 2, 1]);
    assert_eq!(lumas.iter().collect::<HashSet<_>>().len(), LUMAS);
    // Four pictures later is another scene for all it knows, and so is the same number again.
    assert_eq!(history.picture(109).search, None);
    assert_eq!(history.picture(109).search, None);
    assert!(history.picture(110).search.is_some_and(|p| !p.last));
}

/// 30 fps in a stream of 60: every other picture is the one before again, and the new ones are searched as
/// if there were no others.
#[test]
fn a_repeat_gives_its_places_to_the_next_picture() {
    let (mut history, mut without) = (History::default(), History::default());
    for new in 0..10 {
        let look = history.picture(100 + new * 2);
        assert_eq!(look, without.picture(100 + new), "new picture {new}");
        let before = history;
        let repeat = history.picture(101 + new * 2);
        assert_ne!(repeat.slot, look.slot);
        let pair = repeat.search.unwrap();
        assert_eq!(pair.lumas[1], look.slot, "compared with the one before");
        assert!(look.search.is_none_or(|look| look.filled != pair.filled));
        history.again(before);
    }
    // Longer than two pictures may be apart, but every one was looked at.
    for number in 120..130 {
        let before = history;
        assert!(history.picture(number).search.is_some());
        history.again(before);
    }
    let next = history.picture(130);
    assert_eq!(next, without.picture(110));
    assert!(next.search.unwrap().last);
}

#[test]
fn numbers_that_wrap_around_go_on() {
    let mut history = History::default();
    history.picture(u32::MAX);
    assert!(history.picture(0).search.is_some());
}

#[test]
fn a_result_is_never_written_while_it_can_be_drawn() {
    assert_eq!(free_result(None, &[0; RESULTS]), Some(0));
    assert_eq!(free_result(Some(0), &[1, 0, 0]), Some(1));
    assert_eq!(free_result(Some(1), &[2, 0, 0]), Some(2));
    assert_eq!(free_result(Some(1), &[1, 0, 1]), None);
}

#[test]
fn vectors_survive_the_way_into_texels() {
    let sent = [[-14.5, 5.0], [24.25, -0.125], [0.0, 111.9375], [1e9, 1e-9]];
    let texels = texels(&sent);
    let back: Vec<_> = texels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|t| [0, 1].map(|k| crate::stream::frame_gen_vt::half(t[k])))
        .collect();
    assert_eq!(back[..3], sent[..3]);
    assert_eq!(back[3], [65504.0, 0.0]);
    assert!(texels.as_chunks::<4>().0.iter().all(|t| t[2..] == [0, 0]));
}
