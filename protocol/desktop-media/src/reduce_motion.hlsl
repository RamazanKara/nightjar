// One vector per 16x16 block, in pixels, from what a driver's motion search wrote
// (motion_search.rs, `Reduce`). Of the driver's vectors in a block the one nearest to all others
// is taken, not their mean: at an edge a mean belongs to neither side.

#ifdef FOR_SPIRV
[[vk::binding(0)]] ByteAddressBuffer found;
[[vk::binding(1)]] [[spv::format_rg16f]] RWTexture2D<float2> vectors;
[[vk::push_constant]] cbuffer Reduce { uint2 foundSize; uint ratio; float unitScale; };
int2 vectorAt(uint2 at) {
    uint both = found.Load((at.y * foundSize.x + at.x) * 4);
    return int2(int(both << 16) >> 16, int(both) >> 16);
}
#elif defined(FOR_SDL)
// SDL's GPU API, whose passes write four channels (frame_gen/generate.py makes reduce.spv).
Texture2D<int2> found : register(t0, space0);
RWTexture2D<float4> vectors : register(u0, space1);
cbuffer Reduce : register(b0, space2) { uint2 foundSize; uint ratio; float unitScale; };
int2 vectorAt(uint2 at) { return found.Load(int3(at, 0)); }
#else
Texture2D<int2> found : register(t0);
RWTexture2D<float2> vectors : register(u0);
cbuffer Reduce : register(b0) { uint2 foundSize; uint ratio; float unitScale; };
int2 vectorAt(uint2 at) { return found.Load(int3(at, 0)); }
#endif

[numthreads(8, 8, 1)]
void reduce(uint3 id : SV_DispatchThreadID) {
    uint width, height;
    vectors.GetDimensions(width, height);
    if (id.x >= width || id.y >= height) return;
    int2 all[16];
    uint count = ratio * ratio;
    uint i, j;
    for (i = 0; i < count; i++)
        all[i] = vectorAt(min(id.xy * ratio + uint2(i % ratio, i / ratio), foundSize - 1));
    int2 best = all[0];
    int least = 0x7fffffff;
    for (i = 0; i < count; i++) {
        int sum = 0;
        for (j = 0; j < count; j++) {
            int2 apart = abs(all[i] - all[j]);
            sum += apart.x + apart.y;
        }
        if (sum < least) { least = sum; best = all[i]; }
    }
#ifdef FOR_SDL
    vectors[id.xy] = float4(float2(best) * unitScale, 0, 0);
#else
    vectors[id.xy] = float2(best) * unitScale;
#endif
}

#if !defined(FOR_SPIRV) && !defined(FOR_SDL)
// The luma picture into the luma plane of a driver's NV12 picture.
Texture2D<float> luma : register(t0);
float4 corner(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3.0 : -1.0, id == 2 ? -3.0 : 1.0, 0.0, 1.0);
}
float plane(float4 at : SV_Position) : SV_Target { return luma.Load(int3(at.xy, 0)); }
#endif
