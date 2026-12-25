// Appended to pyrowave.hlsl for Direct3D 11 only (stream/d3d11.rs, `PlanesPass::draw_direct`), so
// the Vulkan module built from pyrowave.hlsl stays as it is. The entries here draw a picture's
// planes straight into the back buffer, converted and scaled in one pass: what the plane entries
// write into the RGBA64F video texture followed by SDL's own draw of that texture (stream/
// direct_planes.rs `Look`): bilinear scaling, its tone map when the texture's headroom is above
// the output's (TONEMAP_CHROME), its colour scale, and on an sRGB output its encoding and clamp.
// The Vulkan build does the same in `planesDirect` (planes_gpu.rs `direct_uniforms`).
cbuffer Direct : register(b1) {
    // The rectangle the picture fills (x, y, w, h in back buffer pixels) and the picture's
    // visible size in the planes (x, y).
    float4 destination; float4 picture;
    float outputScale; float tonemap1; float tonemap2;
    // Bit 0: the output is sRGB, not scRGB.
    uint directFlags;
    // Frame Warp (stream/frame_warp.rs): the shift in fractions of the picture, then the HUD
    // mask's size in cells (0 for none). All zero draws the picture where it is. Then its lens
    // terms (0, 0, 1, 1 for a flat picture), then its edge fill and HUD probe (`WarpDraw::v2_row`).
    float4 warp;
    float4 warpLens;
    float4 warpV2;
};
// A D3D11VA 4:4:4 surface of the decoder, read in place (a slice of its texture array).
Texture2DArray<float4> surfaceArray : register(t5);
// Frame Warp's HUD mask: byte x / 8 of row y holds cell x in bit x % 8.
Texture2D<float> hudMask : register(t6);
#include "frame_warp.hlsl"
static const float3x3 directTo2020 = { 0.627404, 0.329283, 0.043313, 0.069097, 0.919541, 0.011362, 0.016391, 0.088013, 0.895595 };
static const float3x3 directTo709 = { 1.660496, -0.587656, -0.072840, -0.124547, 1.132895, -0.008348, -0.018154, -0.100597, 1.118751 };
// SDL's sRGBfromLinear, for an output that is not linear.
float3 directSrgb(float3 v) {
    return lerp(pow(abs(v), 1.0 / 2.4) * 1.055 - 0.055, v * 12.92, float3(v <= 0.0031308));
}
// A 4x4 ordered dither in (0, 1), matching pyrowave.hlsl's `orderedDither`.
static const float directBayer[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };
float directOrderedDither(float2 position) {
    uint2 p = uint2(position) & 3;
    return (directBayer[p.y * 4 + p.x] + 0.5) / 16.0;
}
// `fade` is Frame Warp's edge fill (`directAt`), 1 inside the picture.
float4 directFinish(float3 samples, float fade, float2 position) {
    float3 rgb = rgbCode(samples);
    bool srgb = (directFlags & 1) != 0;
    [branch] if (!(srgb && srgbInput() && outputScale == 1 && tonemap2 <= 0)) {
        rgb = linearFromCode(rgb);
        if (tonemap2 > 0) {
            float3 v = mul(directTo2020, rgb);
            float vmax = max(v.r, max(v.g, v.b));
            if (vmax > 0) v *= (1 + tonemap1 * vmax) / (1 + tonemap2 * vmax);
            rgb = mul(directTo709, v);
        }
        rgb *= outputScale;
        if (srgb) rgb = saturate(directSrgb(rgb));
    }
    rgb *= fade;
    if (srgb && (flags & (16 | 64)) != 0) {
        rgb = saturate(rgb + (directOrderedDither(position) - 0.5) / 255.0);
    }
    return float4(rgb, 1);
}
// Where the target pixel is in the picture under Frame Warp (`frameWarp`, in the picture's
// pixels): its centre, kept inside the picture's texels, and in `fade` how bright it is drawn.
float2 directAt(float2 position, out float fade) {
    float2 at = frameWarp((position - destination.xy) * picture.xy / destination.zw, picture.xy, fade);
#ifdef FRAME_GEN
    // A predicted picture: what is here came from there (stream/frame_gen_d3d11/draw.rs).
    at = frameGenSource(at / picture.xy) * picture.xy;
#endif
    return clamp(at, 0.5, picture.xy - 0.5);
}
float3 directSurfaceSamples(float4 texel) {
    float3 samples = (flags & 16) != 0 ? texel.grb : texel.bgr;
    if ((flags & 256) != 0) samples *= 65535.0 / 65472.0;
    return samples;
}
float4 planesDirect(float4 position : SV_Position) : SV_Target {
    float2 visible = picture.xy;
    float fade;
    float2 at = directAt(position.xy, fade);
    uint2 size;
    uint2 lumaSize;
    planeCb.GetDimensions(size.x, size.y);
    planeY.GetDimensions(lumaSize.x, lumaSize.y);
    float3 samples;
    samples.x = planeY.SampleLevel(sampleLinear, at / float2(lumaSize), 0);
    float2 chromaAt = at + float2((flags & 16384) != 0 ? 0.0 : 0.5, 0.0);
    float2 uv = (flags & 32) != 0 ? at / float2(size) : clamp(chromaAt * 0.5, 0.5, visible * 0.5 - 0.5) / float2(size);
    samples.y = planeCb.SampleLevel(sampleLinear, uv, 0);
    samples.z = planeCr.SampleLevel(sampleLinear, uv, 0);
    if ((flags & 64) != 0) samples *= 65535.0 / 1023.0;
    return directFinish(samples - 0.5, fade, position.xy);
}
// The copy of a 4:4:4 decoder picture (surface444.hlsl's `surface`, t4).
float4 surfaceDirect(float4 position : SV_Position) : SV_Target {
    uint2 size;
    surface.GetDimensions(size.x, size.y);
    float fade;
    float4 texel = surface.SampleLevel(sampleLinear, directAt(position.xy, fade) / float2(size), 0);
    return directFinish(directSurfaceSamples(texel) - 0.5, fade, position.xy);
}
float4 surfaceArrayDirect(float4 position : SV_Position) : SV_Target {
    uint3 size;
    surfaceArray.GetDimensions(size.x, size.y, size.z);
    float fade;
    float4 texel = surfaceArray.SampleLevel(sampleLinear, float3(directAt(position.xy, fade) / float2(size.xy), 0), 0);
    return directFinish(directSurfaceSamples(texel) - 0.5, fade, position.xy);
}
// The in-place surface converted into the RGBA64F texture, for what reads the texture.
float4 surfaceArray444(float4 position : SV_Position) : SV_Target {
    float4 texel = surfaceArray.Load(int4(int2(position.xy), 0, 0));
    return float4(linearRgb(directSurfaceSamples(texel) - 0.5), 1);
}
