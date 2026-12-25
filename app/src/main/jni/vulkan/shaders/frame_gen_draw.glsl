// Frame generation (docs/designs/42-frame-generation.md): where a picture moved on by
// pc.params2.w periods is sampled. Its textures are the pipeline's last set, FRAME_GEN_SET; without
// that every pixel is sampled where it is.
#ifdef FRAME_GEN_SET
layout(set = FRAME_GEN_SET, binding = 0) uniform sampler2D motionTex;
layout(set = FRAME_GEN_SET, binding = 1) uniform sampler2D stillTex;
layout(constant_id = 0) const float GRID_MOTION_X = 1.0;
layout(constant_id = 1) const float GRID_MOTION_Y = 1.0;
layout(constant_id = 2) const float GRID_STILL_X = 1.0;
layout(constant_id = 3) const float GRID_STILL_Y = 1.0;
#define frameGen vec4(pc.params2.w, 0.0, 0.0, 0.0)
#define frameGenGrid vec4(GRID_MOTION_X, GRID_MOTION_Y, GRID_STILL_X, GRID_STILL_Y)

#include "draw.glsl"

vec2 frameGenUv(vec2 uv) {
    return pc.warpRect.xy + frameGenSource((uv - pc.warpRect.xy) / pc.warpRect.zw) * pc.warpRect.zw;
}
#else
#define frameGenUv(uv) (uv)
#endif
