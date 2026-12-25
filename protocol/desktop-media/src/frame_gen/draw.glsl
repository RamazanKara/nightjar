// Frame generation's draw function in GLSL, for OpenGL ES 3.0 and later and Vulkan: draw.hlsl beside
// this file, line for line. A shader that takes it over declares `frameGen` and `frameGenGrid`
// (vec4 each) and the samplers `motionTex` and `stillTex`, linear and clamped to the edge, highp.
// Row 0 of every picture here is its top.

vec2 frameGenVector(vec2 uv) {
    return textureLod(motionTex, clamp(uv, 0.0, 1.0) * frameGenGrid.xy, 0.0).xy * frameGen.x;
}

bool frameGenStill(vec2 uv) {
    return textureLod(stillTex, clamp(uv, 0.0, 1.0) * frameGenGrid.zw, 0.0).r > 0.5;
}

vec2 frameGenSource(vec2 uv) {
    if (frameGen.x <= 0.0 || frameGenStill(uv)) return uv;
    vec2 from = uv - frameGenVector(uv);
    from = uv - frameGenVector(from);
    from = uv - frameGenVector(from);
    from = clamp(uv - frameGenVector(from), 0.0, 1.0);
    return frameGenStill(from) ? uv : from;
}
