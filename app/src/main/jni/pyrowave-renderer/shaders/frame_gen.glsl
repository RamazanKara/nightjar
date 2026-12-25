// Frame generation (docs/designs/42-frame-generation.md), for the pyrowave-renderer shaders built with
// -DFRAME_GEN_SET, the pipeline's last set: where a picture moved on by FRAME_GEN_PHASE periods (a push
// constant of the including shader) is sampled. As vulkan/shaders/frame_gen_draw.glsl, over the whole
// picture with its origin top left (pyroSourceUv).
layout(set = FRAME_GEN_SET, binding = 0) uniform sampler2D motionTex;
layout(set = FRAME_GEN_SET, binding = 1) uniform sampler2D stillTex;
layout(constant_id = 0) const float GRID_MOTION_X = 1.0;
layout(constant_id = 1) const float GRID_MOTION_Y = 1.0;
layout(constant_id = 2) const float GRID_STILL_X = 1.0;
layout(constant_id = 3) const float GRID_STILL_Y = 1.0;
#define frameGen vec4(FRAME_GEN_PHASE, 0.0, 0.0, 0.0)
#define frameGenGrid vec4(GRID_MOTION_X, GRID_MOTION_Y, GRID_STILL_X, GRID_STILL_Y)

#include "draw.glsl"
