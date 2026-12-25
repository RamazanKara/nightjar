// Shared by the fragment shaders: the push constants, and turning the video's non-linear R'G'B'
// into the output's.

// Keep in sync with PushConstants in vulkan_renderer.cpp
layout(push_constant) uniform PushConstants {
    vec4 uvRect;
    vec4 uvClamp;
    vec4 params;   // x = dither amplitude, y = frame counter, z = output mode, w = content peak nits
    vec4 params2;  // x = SDR reference white nits, y = quarter turns clockwise to pre-rotate by, z = HDR passthrough transfer (0=SDR, 1=PQ, 2=HLG), w = how far on the picture is moved (frame_gen_draw.glsl)
    vec4 warp;     // Frame Warp (video_warp.frag): xy = shift of the picture's centre as fractions of the picture, z = 1 to keep the HUD mask in place
    vec4 warpRect; // Frame Warp: xy = UV of the picture's top-left corner, zw = its UV size (the crop less any padding)
    vec4 warpLens; // Frame Warp: the lens terms the rest of the picture is turned through, xy = k, zw = h00, h11 (0, 0, 1, 1 for a flat picture)
    vec4 warpV2;   // Frame Warp's row (frame_warp_v2_pc.h): x = edge fill strength, y = HUD probe reach in mask cells, zw = off-diagonal homography [h01, h10]
} pc;

const float OUTPUT_PASSTHROUGH = 0.0;
const float OUTPUT_PQ_TO_SDR = 1.0;
const float OUTPUT_HLG_TO_SDR = 2.0;

#include "hlg.glsl"

// Interleaved gradient noise (Jimenez 2014). Its energy sits at high spatial frequencies
// like blue noise, so the dither reads as fine grain rather than blotches.
float ign(vec2 p) {
    return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

// SMPTE ST 2084 EOTF, returning linear light where 1.0 is 10000 nits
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

// HLG signal to normalised linear scene light, and back
vec3 hlgToLinear(vec3 e) {
    return vec3(hlgInverseOetf(e.r), hlgInverseOetf(e.g), hlgInverseOetf(e.b));
}

vec3 linearToHlg(vec3 y) {
    return vec3(hlgOetf(y.r), hlgOetf(y.g), hlgOetf(y.b));
}

// HLG signal to display light in nits on the BT.2100 reference display: the inverse OETF, then
// the OOTF, which raises the scene luminance to the system gamma
vec3 hlgToNits(vec3 e) {
    vec3 scene = hlgToLinear(e);
    float ys = dot(scene, vec3(0.2627, 0.6780, 0.0593));
    return pc.params.w * pow(ys, HLG_SYSTEM_GAMMA - 1.0) * scene;
}

// Linear BT.2020 light where 1.0 is SDR white, from a picture whose peak is pc.params.w nits:
// map to SDR BT.709
vec3 linearToSdr(vec3 lin) {
    float sdrWhite = pc.params2.x;

    // BT.2020 to BT.709 primaries (column-major)
    lin = mat3(1.6605, -0.1246, -0.0182,
              -0.5876,  1.1329, -0.1006,
              -0.0728, -0.0083,  1.1187) * lin;
    lin = max(lin, 0.0);

    // Extended Reinhard on luminance, with the content peak mapped to SDR white
    float white = max(pc.params.w / sdrWhite, 1.0);
    float l = dot(lin, vec3(0.2126, 0.7152, 0.0722));
    if (l > 0.0) {
        float lt = l * (1.0 + l / (white * white)) / (1.0 + l);
        lin *= lt / l;
    }

    return pow(clamp(lin, 0.0, 1.0), vec3(1.0 / 2.2));
}

// HDR10 or HLG content on a surface that cannot take it: map to SDR BT.709
vec3 pqToSdr(vec3 e) {
    return linearToSdr(pqToLinear(e) * (10000.0 / pc.params2.x));
}

vec3 hlgToSdr(vec3 e) {
    return linearToSdr(hlgToNits(e) / pc.params2.x);
}

#ifdef LUT3D
#ifdef LUT3D_SET2
#define LUT_SET 2
#else
#define LUT_SET 1
#endif
layout(set = LUT_SET, binding = 0) uniform sampler3D uLut3d;
layout(set = LUT_SET, binding = 1) uniform LutParams {
    vec4 domainMinSize; // xyz = domainMin, w = lutSize
    vec4 domainInvSpan; // xyz = 1.0 / (domainMax - domainMin), w = reserved
} lutParams;

vec3 applyLut3D(vec3 c) {
    vec3 norm = clamp((c - lutParams.domainMinSize.xyz) * lutParams.domainInvSpan.xyz, 0.0, 1.0);
    float n = lutParams.domainMinSize.w;
    vec3 uvw = norm * ((n - 1.0) / n) + (0.5 / n);
    return clamp(texture(uLut3d, uvw).rgb, 0.0, 1.0);
}
#endif

vec3 toneMapColor(vec3 color) {
    if (pc.params.z == OUTPUT_PQ_TO_SDR) {
        color = pqToSdr(color);
    }
    else if (pc.params.z == OUTPUT_HLG_TO_SDR) {
        color = hlgToSdr(color);
    }
    return color;
}

vec4 ditherAndEmit(vec3 color) {
    float amplitude = pc.params.x;
    if (amplitude > 0.0) {
        // Triangular dither of +/- 1 LSB from two decorrelated noise samples, moved each
        // frame so the pattern averages out over time instead of sitting still.
        vec2 p = gl_FragCoord.xy + 5.588238 * mod(pc.params.y, 64.0);
        float n = ign(p) + ign(p + vec2(47.0, 17.0)) - 1.0;
        color += n * amplitude;
    }

    return vec4(color, 1.0);
}

vec4 outputColor(vec3 color) {
    color = toneMapColor(color);
#ifdef LUT3D
    color = applyLut3D(color);
#endif
    return ditherAndEmit(color);
}
