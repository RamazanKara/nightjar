#version 450

// A decoded picture's luma at the searched size (docs/designs/42-frame-generation.md), from a
// texture the renderer samples as R'G'B' or as plain luma: `weights` rgb of the sample, plus w.
layout(set = 0, binding = 0) uniform sampler2D uPicture;
layout(push_constant) uniform Luma {
    vec4 picture;
    vec4 weights;
    // How far from its middle an output pixel's four samples are, as part of the image: 0 where
    // one filtered sample covers it
    vec4 spread;
} pc;

layout(location = 0) in vec2 vUv;
layout(location = 0) out float outLuma;

vec3 at(vec2 uv) { return texture(uPicture, uv).rgb; }

void main() {
    vec3 c;
    if (pc.spread.x > 0.0 || pc.spread.y > 0.0) {
        vec2 s = pc.spread.xy;
        c = (at(vUv + s) + at(vUv - s) + at(vUv + vec2(s.x, -s.y)) + at(vUv - vec2(s.x, -s.y))) * 0.25;
    } else {
        c = at(vUv);
    }
    outLuma = dot(c, pc.weights.rgb) + pc.weights.w;
}
