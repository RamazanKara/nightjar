#version 450
#extension GL_GOOGLE_include_directive : require
#include "rotation.glsl"
// Adapted from joemossjr16/artemis-android-pyrowave (GPL-3.0).
layout(location = 0) in vec2 v_uv;
layout(location = 0) out vec4 frag;
layout(set = 0, binding = 0) uniform sampler2D u_y;
layout(set = 0, binding = 1) uniform sampler2D u_cb;
layout(set = 0, binding = 2) uniform sampler2D u_cr;
#ifdef FRAME_GEN_SET
layout(push_constant) uniform Color { int ten_bit; int hdr; int full_range; int rotationQuarterTurns; int hlg; float phase; } color;
#define FRAME_GEN_PHASE color.phase
#include "frame_gen.glsl"
#else
layout(push_constant) uniform Color { int ten_bit; int hdr; int full_range; int rotationQuarterTurns; int hlg; } color;
#endif
#include "ycbcr.glsl"
#ifdef FRAME_WARP
#include "frame_warp.glsl"
#include "../../vulkan/shaders/hlg.glsl"

vec3 hlgToLinear(vec3 e) {
    return vec3(hlgInverseOetf(e.r), hlgInverseOetf(e.g), hlgInverseOetf(e.b));
}

vec3 linearToHlg(vec3 y) {
    return vec3(hlgOetf(y.r), hlgOetf(y.g), hlgOetf(y.b));
}

// SMPTE ST 2084 EOTF, returning linear light where 1.0 is 10000 nits (matching vulkan/shaders/video_common.glsl)
vec3 pqToLinear(vec3 e) {
    const float m1 = 0.1593017578125;
    const float m2 = 78.84375;
    const float c1 = 0.8359375;
    const float c2 = 18.8515625;
    const float c3 = 18.6875;
    vec3 ep = pow(max(e, 0.0), vec3(1.0 / m2));
    return pow(max(ep - c1, 0.0) / (c2 - c3 * ep), vec3(1.0 / m1));
}

// SMPTE ST 2084 inverse EOTF (OETF), mapping linear light (1.0 = 10000 nits) to PQ signal
vec3 linearToPq(vec3 y) {
    const float m1 = 0.1593017578125;
    const float m2 = 78.84375;
    const float c1 = 0.8359375;
    const float c2 = 18.8515625;
    const float c3 = 18.6875;
    vec3 ym = pow(clamp(y, 0.0, 1.0), vec3(m1));
    return pow((c1 + c2 * ym) / (1.0 + c3 * ym), vec3(m2));
}
#endif
#ifdef LUT3D
#include "lut3d.glsl"
#endif

void main() {
    vec2 uv = pyroSourceUv(v_uv, color.rotationQuarterTurns);
#ifdef FRAME_WARP
    float warpFade;
    uv = frameWarpUv(uv, warpFade);
#endif
#ifdef FRAME_GEN_SET
#ifdef FRAME_WARP
    if (!frameWarpHud) uv = frameGenSource(uv);
#else
    uv = frameGenSource(uv);
#endif
#endif
    vec3 rgb = pyroPlanesToRgb(uv, color.ten_bit, color.hdr, color.full_range);
#ifdef FRAME_WARP
    if (warpFade < 1.0) {
        if (color.hdr != 0) {
            // Attenuate in linear light so border vignette never shifts hue on PQ or HLG.
            if (color.hlg != 0) {
                rgb = linearToHlg(hlgToLinear(clamp(rgb, 0.0, 1.0)) * warpFade);
            } else {
                rgb = linearToPq(pqToLinear(clamp(rgb, 0.0, 1.0)) * warpFade);
            }
        } else {
            rgb *= warpFade;
        }
    }
#endif
    rgb = clamp(rgb, 0.0, 1.0);
#ifdef LUT3D
    rgb = applyLut3D(rgb);
#endif
    frag = vec4(rgb, 1.0);
}
