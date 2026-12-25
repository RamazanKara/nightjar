// A picture's luma at the size it is searched at, for frame generation on Direct3D 11
// (stream/frame_gen_d3d11.rs). With ARRAY the picture is a slice of the decoder's textures.
#ifdef ARRAY
Texture2DArray<float4> picture : register(t0);
#else
Texture2D<float4> picture : register(t0);
#endif
SamplerState smp : register(s0);
RWTexture2D<unorm float> luma : register(u0);
cbuffer Take : register(b0) {
    // Which channels make the luma, and by how much.
    float4 pick;
    // The picture's part of its texture, and half a texel of it.
    float2 part; float2 halfTexel;
    float2 size;
    // Samples a pixel each way: each is the mean of up to 2x2 of the picture's.
    uint taps; uint unused;
};

[numthreads(8, 8, 1)]
void take(uint3 id : SV_DispatchThreadID) {
    if (any(float2(id.xy) >= size)) return;
    float sum = 0;
    for (uint i = 0; i < taps * taps; i++) {
        float2 p = (float2(id.xy) + (float2(i % taps, i / taps) + 0.5) / float(taps)) / size;
        // Never beyond the picture: the decoder's textures are larger than it.
        p = min(p * part, part - halfTexel);
#ifdef ARRAY
        sum += dot(picture.SampleLevel(smp, float3(p, 0), 0), pick);
#else
        sum += dot(picture.SampleLevel(smp, p, 0), pick);
#endif
    }
    luma[id.xy] = saturate(sum / float(taps * taps));
}
