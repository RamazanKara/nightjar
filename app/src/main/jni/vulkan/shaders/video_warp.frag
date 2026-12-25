#version 450
#extension GL_GOOGLE_include_directive : require

// Frame Warp (docs/frame-warp.md): video.frag with each pixel sampled where the turn the host has
// not drawn yet brings it from, except where the host's HUD mask says the content stays put. The
// picture's centre moves by the shift and the rest is turned through the lens terms, as a camera
// turning shows it; a flat picture's terms leave every pixel at its position less the shift.
// Past the picture's edge the shifted position is taken back inside and darkened with the
// distance, and a pixel whose shifted position lands on the HUD looks back along the shift for the
// scene behind it, as the host's row says (pc.warpV2, frame_warp_v2_pc.h). nightjar_core's
// frame_warp_v2::edge_v2 and hud_probe are the references (frame_warp.glsl and warp.frag alike).

// The sampler carries an immutable VkSamplerYcbcrConversion, as in video.frag.
layout(set = 0, binding = 0) uniform sampler2D uVideo;
// One byte per cell over the picture, rows from the top, set where the HUD stays put. Nearest,
// clamped to the edge, as large as the host's mask.
layout(set = 1, binding = 0) uniform sampler2D uHud;

#include "video_common.glsl"
#include "frame_gen_draw.glsl"

layout(location = 0) in vec2 vUv;
layout(location = 0) out vec4 outColor;

// The edge fill (frame_warp_v2::edge_v2): a turned position `p` past an edge taken back inside by a
// quarter of how far past it is, held inside the picture; `fade` darkens it by up to `strength`
// along a smoothstep over the first 8% of the picture past the edge.
vec2 frameWarpEdgeV2(vec2 p, float strength, out float fade) {
    vec2 outside = max(-p, p - 1.0);
    fade = 1.0 - clamp(strength, 0.0, 1.0) * smoothstep(0.0, 0.08, max(outside.x, outside.y));
    vec2 inside = mix(p, mix(-p * 0.25, 1.0 - (p - 1.0) * 0.25, greaterThan(p, vec2(1.0))),
                      greaterThan(outside, vec2(0.0)));
    return clamp(inside, 0.0, 1.0);
}

// The HUD probe (frame_warp_v2::hud_probe), for a turned position `p` whose fill lands on the HUD:
// up to pc.warpV2.y points one mask cell apart back along the shift, each through the edge fill.
// True with the first off the HUD in `at` and its brightness in `fade`.
bool frameWarpProbe(vec2 p, out vec2 at, out float fade) {
    // A shift too short to square (its direction undefined) probes nothing: the pixel stays
    if (dot(pc.warp.xy, pc.warp.xy) == 0.0) return false;
    // One mask cell along the shift's direction, per axis
    vec2 cell = normalize(pc.warp.xy) / vec2(textureSize(uHud, 0));
    for (int k = 1; k <= 8; ++k) {
        if (float(k) > pc.warpV2.y) break;
        at = frameWarpEdgeV2(p - float(k) * cell, pc.warpV2.x, fade);
        if (texture(uHud, at).r <= 0.5) return true;
    }
    return false;
}

void main() {
    vec2 uv = vUv;
    float fade = 1.0;
    vec2 borderTangent = vec2(0.0);
#ifdef FRAME_GEN_SET
    bool moves = true;
#endif
    // The shift is the same for every pixel, so this branch is too: without one, no mask is read
    if (pc.warp.x != 0.0 || pc.warp.y != 0.0 || pc.warpV2.z != 0.0 || pc.warpV2.w != 0.0) {
        // 0 to 1 over the picture, which a decoder's padding can leave narrower than the crop drawn
        vec2 picture = (vUv - pc.warpRect.xy) / pc.warpRect.zw;
        // The mask's cell is the one this pixel is in, unshifted
        bool hud = false;
        if (pc.warp.z > 0.5) {
            hud = texture(uHud, picture).r > 0.5;
        }
#ifdef FRAME_GEN_SET
        moves = !hud;
#endif
        if (!hud) {
            // From the picture's centre, turned in 3D via exact rotational homography
            // (nightjar_core's frame_warp::source_homography): picture - pc.warp.xy for a flat picture
            vec2 q = picture - 0.5;
            vec2 num = vec2(q.x * pc.warpLens.z + q.y * pc.warpV2.z,
                            q.x * pc.warpV2.w + q.y * pc.warpLens.w) - pc.warp.xy;
            vec2 p = 0.5 + num / max(1.0 + dot(q, pc.warpLens.xy), 0.25);
            float edgeFade;
            vec2 shifted = frameWarpEdgeV2(p, pc.warpV2.x, edgeFade);
            // Where the shifted position lands on the HUD, the scene behind it is not in the
            // picture: the probe looks for it a few cells back along the shift, and without it this
            // pixel stays where it is rather than drawing the HUD a second time beside itself.
            bool found = pc.warp.z <= 0.5 || texture(uHud, shifted).r <= 0.5;
            if (!found) {
                found = frameWarpProbe(p, shifted, edgeFade);
            }
            if (found) {
                fade = edgeFade;
                vec2 outDist = max(-p, p - 1.0);
                if (max(outDist.x, outDist.y) > 0.0) {
                    // Tangential blur axis along the uncovered border (zero cost on interior pixels)
                    borderTangent = outDist.x >= outDist.y ? vec2(0.0, 0.0025) : vec2(0.0025, 0.0);
                }
                uv = pc.warpRect.xy + shifted * pc.warpRect.zw;
            }
        }
    }
#ifdef FRAME_GEN_SET
    // What moves on its own, from where the turned pixel is
    if (moves) uv = frameGenUv(uv);
#endif
    vec2 clampedUv = clamp(uv, pc.uvClamp.xy, pc.uvClamp.zw);
    vec3 sampled = texture(uVideo, clampedUv).rgb;
    if (borderTangent.x != 0.0 || borderTangent.y != 0.0) {
        vec2 stepUv = borderTangent * pc.warpRect.zw;
        vec3 s0 = texture(uVideo, clamp(clampedUv - stepUv, pc.uvClamp.xy, pc.uvClamp.zw)).rgb;
        vec3 s1 = texture(uVideo, clamp(clampedUv + stepUv, pc.uvClamp.xy, pc.uvClamp.zw)).rgb;
        sampled = sampled * 0.5 + (s0 + s1) * 0.25;
    }
#ifdef LUT3D
    // Calibrated variant: tone map and apply Warp edge fade in display-referred RGB before LUT + dither.
    vec3 mapped = toneMapColor(sampled);
    if (fade < 1.0) {
        if (pc.params.z == OUTPUT_PASSTHROUGH && pc.params2.z > 0.5 && pc.params2.z < 1.5) {
            mapped = linearToPq(pqToLinear(mapped) * fade);
        } else if (pc.params.z == OUTPUT_PASSTHROUGH && pc.params2.z > 1.5) {
            mapped = linearToHlg(hlgToLinear(mapped) * fade);
        } else {
            mapped *= fade;
        }
    }
    outColor = ditherAndEmit(applyLut3D(mapped));
#else
    outColor = outputColor(sampled);
    if (fade < 1.0) {
        if (pc.params.z == OUTPUT_PASSTHROUGH && pc.params2.z > 0.5 && pc.params2.z < 1.5) {
            // PQ HDR passthrough: attenuate in linear light so border vignette never shifts hue
            outColor.rgb = linearToPq(pqToLinear(outColor.rgb) * fade);
        } else if (pc.params.z == OUTPUT_PASSTHROUGH && pc.params2.z > 1.5) {
            // HLG HDR passthrough: attenuate in linear scene light so border vignette preserves hue
            outColor.rgb = linearToHlg(hlgToLinear(outColor.rgb) * fade);
        } else {
            outColor.rgb *= fade;
        }
    }
#endif
}
