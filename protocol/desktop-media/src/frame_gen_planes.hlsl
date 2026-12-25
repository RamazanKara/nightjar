// Frame generation's two passes over a picture's own planes on Metal, where a decoded picture is a luma
// plane and one with both chromas (docs/designs/42-frame-generation.md). A predicted picture is written
// in the form the decoder writes one, so that everything after it (colour, HDR, scaling, Frame Warp)
// treats both alike. Made into src/metal by its generate.py.

Texture2D<float4> in0 : register(t0, space0);
Texture2D<float4> motionTex : register(t1, space0);
Texture2D<float4> stillTex : register(t2, space0);
SamplerState motionSampler : register(s0, space0);
RWTexture2D<float4> result : register(u0, space1);
cbuffer Planes : register(b0, space2) {
    float4 frameGen;
    float4 frameGenGrid;
};

#include "frame_gen/draw.hlsl"

// `luma`: the plane t0 at the output's size, a half, a quarter or an eighth of its own or the same. Each
// output texel is the mean of those it covers. With ten bits the plane's value already is the top of
// the code.
[numthreads(8, 8, 1)]
void luma(uint3 id : SV_DispatchThreadID) {
    uint w, h, planeW, planeH;
    result.GetDimensions(w, h);
    in0.GetDimensions(planeW, planeH);
    if (id.x >= w || id.y >= h) return;
    // One linear sample is the mean of 2 x 2 texels when it lies between them.
    uint taps = max(planeW / w / 2, 1);
    float sum = 0;
    for (uint y = 0; y < taps; y++)
        for (uint x = 0; x < taps; x++)
            sum += in0.SampleLevel(motionSampler, (float2(id.xy) + (float2(x, y) + 0.5) / taps) / float2(w, h), 0).r;
    result[id.xy] = float4(sum / (taps * taps), 0, 0, 0);
}

// `moved`: the plane t0 moved on by the vectors, at its own size.
[numthreads(8, 8, 1)]
void moved(uint3 id : SV_DispatchThreadID) {
    uint w, h;
    result.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    float2 uv = (float2(id.xy) + 0.5) / float2(w, h);
    float2 from = frameGenSource(uv);
    // What stands still stays as sharp as it came.
    result[id.xy] = all(from == uv) ? in0.Load(int3(id.xy, 0)) : in0.SampleLevel(motionSampler, from, 0);
}
