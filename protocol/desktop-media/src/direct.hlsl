// Draws a decoded NV12 or P010 picture straight into SDL's back buffer (stream/direct.rs), from a
// slice of the decoder's texture array or from the SDL video texture, with the color conversion
// and tone mapping of SDL's D3D11 renderer (D3D11_PixelShader_Common.hlsli). The tone map's
// headroom comes per frame from Dolby Vision, HDR10+ or the measured peak (`peak`), which SDL
// cannot take, and HLG pictures (which SDL cannot draw) are rendered for the display's peak.

Texture2DArray<float> luma : register(t0);
Texture2DArray<float2> chroma : register(t1);
SamplerState linearClamp : register(s0);
RWByteAddressBuffer histogram : register(u0);

cbuffer Draw : register(b0) {
    float2 picture; float2 textureSize;
    float unused; uint flags; float sdrWhite; float colorScale;
    float tonemap1; float tonemap2; float hlgPeak; float hlgGamma;
    // Frame Warp (stream/frame_warp.rs): the shift in fractions of the picture, then the HUD
    // mask's size in cells (0 for none). All zero draws the picture where it is. Then its lens
    // terms (0, 0, 1, 1 for a flat picture), then its edge fill and HUD probe (`WarpDraw::v2_row`).
    float4 warp;
    float4 warpLens;
    float4 warpV2;
};
// Frame Warp's HUD mask: byte x / 8 of row y holds cell x in bit x % 8.
Texture2D<float> hudMask : register(t2);
#include "frame_warp.hlsl"

// flags: bit 0 10-bit, bit 1 full range, bits 2-3 matrix (0 BT.601, 1 BT.709, 2 BT.2020),
// bit 4 PQ, bit 5 linear (scRGB) output, bit 6 tone map, bit 7 HLG, bit 8 chroma centred between
// two luma columns, bit 9 8-bit ordered dither on sRGB output.
bool flag(uint bit) { return (flags >> bit & 1) != 0; }

// A 4x4 ordered dither in (0, 1), matching pyrowave.hlsl's `orderedDither`.
static const float bayer[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };
float orderedDither(float2 position) {
    uint2 p = uint2(position) & 3;
    return (bayer[p.y * 4 + p.x] + 0.5) / 16.0;
}

float4 vertex(uint id : SV_VertexID, out float2 uv : TEXCOORD0) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    uv = p * picture / textureSize;
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}

// Nonlinear R'G'B' from samples of the planes, as the codes say (packed444.hlsl's linearRgb).
float3 rgbOf(float y, float2 c) {
    bool ten = flag(0);
    bool full = flag(1);
    uint matrixKind = flags >> 2 & 3;
    float scale = ten ? 65535.0 / 64 : 255;
    float factor = ten ? 4 : 1;
    float maximum = ten ? 1023 : 255;
    float luma = (y * scale - (full ? 0 : 16 * factor)) / (full ? maximum : 219 * factor);
    float2 uv = (c * scale - 128 * factor) / (full ? maximum : 224 * factor);
    float3 k = matrixKind == 2 ? float3(0.2627, 0.6780, 0.0593) :
               matrixKind == 0 ? float3(0.299, 0.587, 0.114) : float3(0.2126, 0.7152, 0.0722);
    float r = luma + 2 * (1 - k.r) * uv.y;
    float b = luma + 2 * (1 - k.b) * uv.x;
    return float3(r, (luma - k.r * r - k.b * b) / k.g, b);
}

float3 pqToNits(float3 v) {
    float3 p = pow(abs(v), 1.0 / 78.84375);
    return 10000.0 * pow(max(p - 0.8359375, 0) / (18.8515625 - 18.6875 * p), 1.0 / 0.1593017578125);
}

// BT.2100 HLG: the inverse OETF to scene light, then the OOTF for a display of hlgPeak nits
// (direct.rs `hlg_nits`).
float3 hlgToNits(float3 v) {
    float3 scene = v <= 0.5 ? v * v / 3 : (exp((v - 0.55991073) / 0.17883277) + 0.28466892) / 12;
    float luma = dot(scene, float3(0.2627, 0.6780, 0.0593));
    return luma > 0 ? hlgPeak * pow(luma, hlgGamma - 1) * scene : 0;
}

float srgbToLinear(float v) { return v <= 0.04045 ? v / 12.92 : pow(abs(v + 0.055) / 1.055, 2.4); }
float srgbFromLinear(float v) { return v <= 0.0031308 ? v * 12.92 : pow(abs(v), 1.0 / 2.4) * 1.055 - 0.055; }

static const float3x3 bt2020To709 = {
    { 1.660496, -0.587656, -0.072840 },
    { -0.124547, 1.132895, -0.008348 },
    { -0.018154, -0.100597, 1.118751 }
};

// BT.2020 10-bit SDR OETF inverse (transfer_characteristics = 14) and primaries to linear BT.709.
float3 bt2020SdrToLinear709(float3 v) {
    v = saturate(v);
    float3 lin = lerp(pow(abs((v + 0.0992968268) / 1.0992968268), 1.0 / 0.45), v / 4.5, step(v, 0.081242858));
    return mul(bt2020To709, lin);
}

float4 draw(float4 position : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    // Frame Warp, in the texture's coordinates: the picture spans 0 to picture / textureSize.
    float fade;
    uv = frameWarp(uv, picture / textureSize, fade);
#ifdef FRAME_GEN
    // A predicted picture: what is here came from there (stream/frame_gen_d3d11/draw.rs).
    uv = frameGenSource(uv * textureSize / picture) * picture / textureSize;
#endif
    // Keep the bilinear taps inside the picture: the decoder's surfaces are taller than it.
    float2 lumaAt = clamp(uv, 0.5 / textureSize, (picture - 0.5) / textureSize);
    // 4:2:0 chroma sits on the left luma sample of its pair (chroma_sample_loc_type 0, which
    // hosts encode and AV1 streams signal as CSP_VERTICAL) unless the stream says it is centred,
    // where the texture's own coordinates put it: half a luma pixel right of those.
    float2 chromaAt = clamp(uv + float2(flag(8) ? 0 : 0.5 / textureSize.x, 0), 1.0 / textureSize,
                            (picture - 1.0) / textureSize);
    // Each view covers one slice (FirstArraySlice = slice, ArraySize = 1), so its index is 0.
    float3 rgb = rgbOf(luma.Sample(linearClamp, float3(lumaAt, 0)),
                       chroma.Sample(linearClamp, float3(chromaAt, 0)));
    if (flag(4) || flag(7)) {
        [branch] if (flag(7)) rgb = hlgToNits(saturate(rgb));
        else rgb = pqToNits(saturate(rgb));
        rgb /= sdrWhite;
        if (flag(6)) {
            float peak = max(rgb.r, max(rgb.g, rgb.b));
            if (peak > 0) rgb *= (1 + tonemap1 * peak) / (1 + tonemap2 * peak);
        }
        rgb = mul(bt2020To709, rgb) * colorScale;
        if (!flag(5)) {
            rgb = saturate(float3(srgbFromLinear(rgb.r), srgbFromLinear(rgb.g), srgbFromLinear(rgb.b)));
        }
    } else {
        rgb = saturate(rgb);
        if ((flags >> 2 & 3) == 2) {
            rgb = bt2020SdrToLinear709(rgb) * colorScale;
            if (!flag(5)) {
                rgb = saturate(float3(srgbFromLinear(rgb.r), srgbFromLinear(rgb.g), srgbFromLinear(rgb.b)));
            }
        } else {
            if (flag(5)) rgb = float3(srgbToLinear(rgb.r), srgbToLinear(rgb.g), srgbToLinear(rgb.b));
            rgb *= colorScale;
        }
    }
    rgb *= fade;
    if (!flag(5) && flag(9)) {
        rgb = saturate(rgb + (orderedDither(position.xy) - 0.5) / 255.0);
    }
    return float4(rgb, 1);
}

// A histogram of the PQ-coded maxRGB of every 4th pixel each way, 256 bins, reduced in
// groupshared memory per 64-thread group for the peak the tone map follows without HDR10+.
groupshared uint localHist[256];

[numthreads(8, 8, 1)]
void peak(uint3 id : SV_DispatchThreadID, uint flat : SV_GroupIndex) {
    [unroll]
    for (uint i = 0; i < 4; ++i) {
        localHist[flat * 4 + i] = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    uint2 p = id.xy * 4 + 1;
    if (p.x < (uint)picture.x && p.y < (uint)picture.y) {
        float3 rgb = saturate(rgbOf(luma.Load(int4(p, 0, 0)), chroma.Load(int4(p / 2, 0, 0))));
        uint bin = min(uint(max(rgb.r, max(rgb.g, rgb.b)) * 256), 255);
        InterlockedAdd(localHist[bin], 1);
    }
    GroupMemoryBarrierWithGroupSync();
    [unroll]
    for (uint j = 0; j < 4; ++j) {
        uint idx = flat * 4 + j;
        uint count = localHist[idx];
        if (count > 0) histogram.InterlockedAdd(idx * 4, count);
    }
}
