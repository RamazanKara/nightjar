// Frame generation's draw function (docs/designs/42-frame-generation.md), one definition for every
// HLSL presenter, beside frame_warp.hlsl. A shader includes it after declaring two rows of its
// constants, `frameGen` (x: how far past the newest picture to draw, in picture periods, 0 draws
// it as it came; the rest 0) and `frameGenGrid` (the part of `motionTex` the picture covers, then of
// `stillTex`: size / (ceil(size / 16) * 16) and size / (ceil(size / 8) * 8)), the textures
// `motionTex` (the output of `finish`) and `stillTex` (of `hud`) and `motionSampler`, linear and
// clamped. Positions are fractions of the picture, 0 to 1.

float2 frameGenVector(float2 uv) {
    return motionTex.SampleLevel(motionSampler, saturate(uv) * frameGenGrid.xy, 0).xy * frameGen.x;
}

bool frameGenStill(float2 uv) {
    return stillTex.SampleLevel(motionSampler, saturate(uv) * frameGenGrid.zw, 0).r > 0.5;
}

// Where the output point `uv` samples the newest picture: what will be there came from there.
// With Frame Warp: `frameGenSource(frameWarp(...))`.
float2 frameGenSource(float2 uv) {
    if (frameGen.x <= 0 || frameGenStill(uv)) return uv;
    // The vectors belong to the newest picture's own points, so look for the one that lands here.
    float2 from = uv - frameGenVector(uv);
    from = uv - frameGenVector(from);
    from = uv - frameGenVector(from);
    from = saturate(uv - frameGenVector(from));
    // Never a second HUD beside the one in place.
    return frameGenStill(from) ? uv : from;
}
