#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
// Frame Warp (docs/frame-warp.md): the picture sampled where the turn the PC has not drawn yet
// brings each pixel from, except where the HUD mask says the content stays put. The picture's
// centre moves by the shift and the rest is turned through the lens terms, as a camera turning
// shows it; a flat picture's terms leave every pixel at its position less the shift. Past an edge
// the shifted position is taken back inside and darkened with the distance, and a pixel whose
// shifted position lands on the HUD looks back along the shift for the scene behind it, as the
// PC's row says (uWarpV2; video_warp.frag and frame_warp.glsl alike, nightjar_core's
// frame_warp_v2::edge_v2 and hud_probe the references). uv runs 0 to 1 over the picture with y up
// (upscale.vert); the shift, the lens terms and the mask have y down.
precision highp float;
uniform highp samplerExternalOES source;
uniform mat4 textureTransform;
uniform vec2 halfTexel;
// xy: the shift of the picture's centre as fractions of its width and height; z: 1 to keep the mask's cells unshifted.
uniform vec3 warp;
// The lens terms the rest of the picture is turned through: xy = k, zw = [h00, h11] (0, 0, 1, 1 for a flat picture).
uniform vec4 lens;
// GlesFrameWarpV2: x = the edge fill's strength, y = how many mask cells the HUD probe looks back, zw = off-diagonal homography [h01, h10].
uniform vec4 uWarpV2;
// One byte per cell, rows from the top: set where the HUD stays put. Nearest, clamped, as large as the PC's mask.
uniform lowp sampler2D hudMask;
#ifdef LUT3D
uniform highp sampler3D colorLut;
uniform int lutEnabled;
uniform vec3 lutDomainMin;
uniform vec3 lutDomainInvSpan;
uniform float lutSize;
#endif
in vec2 uv;
out vec4 color;

#ifdef LUT3D
vec3 applyLut3D(vec3 c) {
    vec3 norm = clamp((c - lutDomainMin) * lutDomainInvSpan, 0.0, 1.0);
    vec3 uvw = norm * ((lutSize - 1.0) / lutSize) + (0.5 / lutSize);
    return clamp(texture(colorLut, uvw).rgb, 0.0, 1.0);
}
#endif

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
// up to uWarpV2.y points one mask cell apart back along the shift, each through the edge fill.
// True with the first off the HUD in `at` and its brightness in `fade`.
bool frameWarpProbe(vec2 p, out vec2 at, out float fade) {
    // A shift too short to square (its direction undefined) probes nothing: the pixel stays
    if (dot(warp.xy, warp.xy) == 0.0) return false;
    // One mask cell along the shift's direction, per axis
    vec2 cell = normalize(warp.xy) / vec2(textureSize(hudMask, 0));
    for (int k = 1; k <= 8; ++k) {
        if (float(k) > uWarpV2.y) break;
        at = frameWarpEdgeV2(p - float(k) * cell, uWarpV2.x, fade);
        if (texture(hudMask, at).r <= 0.5) return true;
    }
    return false;
}

#ifdef WARP_PQ
// ST 2084. Only the exposed border changes brightness. The interior and HUD keep
// their original PQ codes, including values between adjacent 8-bit levels.
vec3 fadePq(vec3 rgb, float scale) {
    const float m1 = 0.1593017578125, m2 = 78.84375;
    const float c1 = 0.8359375, c2 = 18.8515625, c3 = 18.6875;
    vec3 e = pow(clamp(rgb, 0.0, 1.0), vec3(1.0 / m2));
    vec3 y = max(e - c1, 0.0) / (c2 - c3 * e) * pow(scale, m1);
    return pow((c1 + c2 * y) / (1.0 + c3 * y), vec3(m2));
}
#endif

void main() {
    vec2 at = uv;
    float fade = 1.0;
    vec2 borderTangent = vec2(0.0);
    // The shift is the same for every pixel, so this branch is too: without one, no mask is read
    if (warp.x != 0.0 || warp.y != 0.0 || uWarpV2.z != 0.0 || uWarpV2.w != 0.0) {
        vec2 picture = vec2(uv.x, 1.0 - uv.y);
        bool hud = false;
        if (warp.z > 0.5) {
            hud = texture(hudMask, picture).r > 0.5;
        }
        if (!hud) {
            // From the picture's centre, turned in 3D via exact rotational homography
            // (nightjar_core's frame_warp::source_homography): picture - warp.xy for a flat picture
            vec2 q = picture - 0.5;
            vec2 num = vec2(q.x * lens.z + q.y * uWarpV2.z,
                            q.x * uWarpV2.w + q.y * lens.w) - warp.xy;
            vec2 p = 0.5 + num / max(1.0 + dot(q, lens.xy), 0.25);
            float edgeFade;
            vec2 shifted = frameWarpEdgeV2(p, uWarpV2.x, edgeFade);
            // Where the shifted position lands on the HUD, the scene behind it is not in the
            // picture: the probe looks for it a few cells back along the shift, and without it this
            // pixel stays where it is rather than drawing the HUD a second time beside itself.
            bool found = warp.z <= 0.5 || texture(hudMask, shifted).r <= 0.5;
            if (!found) {
                found = frameWarpProbe(p, shifted, edgeFade);
            }
            if (found) {
                fade = edgeFade;
                vec2 outDist = max(-p, p - 1.0);
                if (max(outDist.x, outDist.y) > 0.0) {
                    borderTangent = outDist.x >= outDist.y ? vec2(0.0, 0.0025) : vec2(0.0025, 0.0);
                }
                at = vec2(shifted.x, 1.0 - shifted.y);
            }
        }
    }
    at = clamp(at, halfTexel, 1.0 - halfTexel);
    vec3 rgb = texture(source, (textureTransform * vec4(at, 0.0, 1.0)).xy).rgb;
    if (borderTangent.x != 0.0 || borderTangent.y != 0.0) {
        vec2 a0 = clamp(at - borderTangent, halfTexel, 1.0 - halfTexel);
        vec2 a1 = clamp(at + borderTangent, halfTexel, 1.0 - halfTexel);
        vec3 s0 = texture(source, (textureTransform * vec4(a0, 0.0, 1.0)).xy).rgb;
        vec3 s1 = texture(source, (textureTransform * vec4(a1, 0.0, 1.0)).xy).rgb;
        rgb = rgb * 0.5 + (s0 + s1) * 0.25;
    }
#ifdef WARP_PQ
    if (fade < 1.0) rgb = fadePq(rgb, fade);
    fade = 1.0;
#endif
#ifdef LUT3D
    if (lutEnabled != 0) color = vec4(applyLut3D(rgb * fade), 1.0);
    else color = vec4(rgb * fade, 1.0);
#else
    color = vec4(rgb * fade, 1.0);
#endif
}
