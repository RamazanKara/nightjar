//! Reference cases for frame_gen/history.glsl, shared by Direct3D 11 and Android Vulkan.

use crate::frame_warp_v2::edge_v2;

const HISTORY: &str = include_str!("../../../desktop-media/src/frame_gen/history.glsl");

/// Search vectors belong to the newest picture. A prior UV outside either axis
/// has no sample, even if a clamped texture read would return plausible luma.
fn prior(p: [f32; 2], motion: [f32; 4]) -> Option<[f32; 2]> {
    let [x, y, z, w] = motion;
    let [dx, dy] = if z > 1.0 {
        [(z - 4.0) / 16.0, w / 16.0]
    } else {
        [x, y]
    };
    let from = [p[0] - dx, p[1] - dy];
    let margin = |[u, v]: [f32; 2]| u.min(v).min(1.0 - u).min(1.0 - v);
    (margin(p) < 0.0 && margin(from) > 0.0).then_some(from)
}

#[test]
fn turning_back_can_restore_a_strip_but_turning_farther_cannot() {
    // At 1024 pixels wide the preceding picture covered 64 more pixels on the
    // left. The turn exposes 32 of them. The usual fill would repeat pixel 8.
    let p = [-32.0 / 1024.0, 0.5];
    assert_eq!(edge_v2(p, 0.35).0[0], 8.0 / 1024.0);
    for motion in [[-0.0625, 0.0, 0.0, 0.0], [0.0, 0.0, 3.0, 0.0]] {
        assert_eq!(prior(p, motion), Some([32.0 / 1024.0, 0.5]));
        assert_eq!(prior([-0.0625, 0.5], motion), None);
        assert_eq!(prior([-0.125, 0.5], motion), None);
        assert_eq!(prior([0.1, 0.5], motion), None);
        assert_eq!(prior([p[0], -0.01], motion), None);
    }
    assert_eq!(prior(p, [0.0625, 0.0, 0.0, 0.0]), None);
    assert_eq!(
        prior([1.03125, 1.03125], [0.0, 0.0, 5.0, 1.0]),
        Some([0.96875; 2])
    );
}

#[test]
fn the_draw_uses_both_hud_masks_and_checks_two_points_in_the_overlap() {
    let passes = include_str!("../../../desktop-media/src/frame_gen/passes.hlsl");
    assert!(passes.contains("prior.y, max(still, prior.x)"));
    assert!(passes.contains("clamp(full, -0.125, 0.125) * 16 + float2(4, 0)"));
    for guard in [
        "motion.z > 1.0 ? (motion.zw - vec2(4.0, 0.0)) / 16.0 : motion.xy",
        "prior = p - full",
        "outside <= 0.0 || frameGen.x <= 0.0",
        "margin <= 0.0 || length(residual * cells) > 1.0 || historyHud(prior)",
        "max(historyError(edge, edge - full), historyError(inner, inner - full))",
        "old.w > 0.0 || now.w > 0.0",
        "clamp(old.z - now.y, -0.10, 0.10)",
    ] {
        assert!(HISTORY.contains(guard), "history.glsl lacks {guard}");
    }
}
