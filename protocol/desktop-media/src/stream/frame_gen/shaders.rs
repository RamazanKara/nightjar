//! Frame generation's generated shaders are of the sources as they are (`src/frame_gen/generate.py`
//! makes them, no build does): whoever changes one and forgets that sees it on every platform.

use sha2::{Digest, Sha256};

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The recorded hash of `name`.
fn recorded(name: &str) -> &'static str {
    include_str!("../../frame_gen/built_from.txt")
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("{name} is not in built_from.txt"))
}

#[test]
fn the_shaders_were_generated_from_their_sources_as_they_are() {
    for (name, source) in [
        ("passes.hlsl", include_str!("../../frame_gen/passes.hlsl")),
        ("moved.hlsl", include_str!("../../frame_gen/moved.hlsl")),
        ("draw.hlsl", include_str!("../../frame_gen/draw.hlsl")),
        (
            "reduce_motion.hlsl",
            include_str!("../../reduce_motion.hlsl"),
        ),
    ] {
        assert_eq!(
            sha(source.replace("\r\n", "\n").as_bytes()),
            recorded(name),
            "{name} changed: run generate.py"
        );
    }
    macro_rules! spirv {
        ($($name:literal)*) => {
            [$(($name, include_bytes!(concat!("../../frame_gen/", $name)).as_slice())),*]
        };
    }
    for (name, code) in spirv!(
        "search.spv" "cells.spv" "hud.spv" "middle.spv" "fill.spv" "errors.spv" "gate.spv"
        "compare.spv" "finish.spv" "corner.spv" "moved.spv" "low.spv" "reduce.spv"
    ) {
        assert_eq!(sha(code), recorded(name), "{name}: run generate.py");
    }
}

/// Metal and OpenGL ES come from the SPIR-V, whose hash they carry.
#[test]
fn metal_and_opengl_es_carry_the_hash_of_their_spirv() {
    macro_rules! forms {
        ($($name:literal)*) => {
            [$((
                $name,
                include_str!(concat!("../../frame_gen/", $name, ".metal")),
                include_str!(concat!(
                    "../../../../../app/src/main/assets/shaders/frame_gen/", $name, ".comp"
                )),
            )),*]
        };
    }
    for (name, metal, es) in
        forms!("search" "cells" "hud" "middle" "fill" "errors" "gate" "compare" "finish")
    {
        let hash = recorded(&format!("{name}.spv"));
        for (form, line) in [("metal", metal.lines().next()), ("comp", es.lines().nth(1))] {
            assert!(
                line.is_some_and(|line| line.contains(hash)),
                "{name}.{form}: run generate.py"
            );
        }
    }
}
