// A predicted picture in the planes of the one it is made from, for renderers of SDL's GPU API
// (docs/designs/42-frame-generation.md): the plane t0 with its texels where the motion takes them.
// Everything after it (color, HDR, scaling, Frame Warp) then treats both alike. One draw of
// `corner`'s triangle a plane, as large as the plane.

Texture2D<float4> plane : register(t0, space2);
Texture2D<float4> motionTex : register(t1, space2);
Texture2D<float4> stillTex : register(t2, space2);
SamplerState motionSampler : register(s0, space2);
cbuffer Moved : register(b0, space3) {
    float4 frameGen;
    float4 frameGenGrid;
    float4 extent; // the plane's size, and that of the picture in it
};

#include "draw.hlsl"

float4 corner(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? 3 : -1, 0, 1);
}

float4 moved(float4 position : SV_Position) : SV_Target {
    float2 uv = position.xy / extent.zw;
    float2 from = frameGenSource(uv);
    // What stands still stays as sharp as it came.
    if (all(from == uv)) return plane.Load(int3(position.xy, 0));
    return plane.SampleLevel(motionSampler, clamp(from * extent.zw, 0.5, extent.zw - 0.5) / extent.xy, 0);
}

// A luma plane whose 10-bit codes are in the low bits of its 16 (software decoding), at the search's
// size and brightness: a copy cannot scale values. `extent` has the plane's texels for each one here.
float4 low(float4 position : SV_Position) : SV_Target {
    float2 texels;
    plane.GetDimensions(texels.x, texels.y);
    return plane.SampleLevel(motionSampler, position.xy * extent.xy / texels, 0) * (65535.0 / 1023.0);
}
