#version 450

// The whole picture, row 0 at the top. `picture`: its left, top, width and height within the image.
layout(push_constant) uniform Luma {
    vec4 picture;
    vec4 weights;
    vec4 spread;
} pc;

layout(location = 0) out vec2 vUv;

void main() {
    vec2 at = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    vUv = pc.picture.xy + at * pc.picture.zw;
    gl_Position = vec4(at * 2.0 - 1.0, 0.0, 1.0);
}
