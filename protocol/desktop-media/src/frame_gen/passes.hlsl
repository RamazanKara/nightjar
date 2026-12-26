// Frame generation's compute passes (docs/designs/42-frame-generation.md): the own block search and
// the check, for every platform. One entry point a pass. `generate.py` beside this file makes the
// SPIR-V, Metal and OpenGL ES forms; Direct3D 11 compiles this file (cs_5_0, without VULKAN).
//
// Every pass reads its textures at t0 and up (the names behind each pass's `#define`s), writes one
// RGBA16F texture at u0 and has the constants `FrameGen` at b0. All samplers are linear and clamp.
// Dispatch `groups = ceil(output size / 8)` where not said otherwise.
//
// "Luma" is a picture at `search_size` in R8 with five mip levels, each half of the one before.
// Vectors are in pixels of its first level, as in frame_gen.rs: what the newest picture shows at
// `p` was at `p - v` in the one before.

#ifdef VULKAN
#define TEXTURES space0
#define OUTPUT space1
#define CONSTANTS space2
Texture2D<float4> in0 : register(t0, TEXTURES);
Texture2D<float4> in1 : register(t1, TEXTURES);
Texture2D<float4> in2 : register(t2, TEXTURES);
Texture2D<float4> in3 : register(t3, TEXTURES);
SamplerState smp : register(s0, TEXTURES);
RWTexture2D<float4> result : register(u0, OUTPUT);
cbuffer FrameGen : register(b0, CONSTANTS) {
#else
Texture2D<float4> in0 : register(t0);
Texture2D<float4> in1 : register(t1);
Texture2D<float4> in2 : register(t2);
Texture2D<float4> in3 : register(t3);
Texture2D<float4> in4 : register(t4);
Texture2D<float4> in5 : register(t5);
SamplerState smp : register(s0);
RWTexture2D<float4> result : register(u0);
cbuffer FrameGen : register(b0) {
#endif
    // The luma picture's width and height.
    float2 size;
    // The mip level the search pass works on, 4 to 0.
    uint level;
    // FG_* below.
    uint flags;
};

// The last picture's vectors (t3 of the search) and HUD (t1 of `hud`) are there.
static const uint FG_LAST = 1;
// Frame Warp moves the camera: the result has only what moves differently.
static const uint FG_LESS_CAMERA = 2;
#ifndef VULKAN
static const uint FG_DRIVER_GRID = 4;
#endif

static const float BLOCK = 16;
static const float CELL = 8;

float2 blocks() { return ceil(size / BLOCK); }

// --- Search -------------------------------------------------------------------------------------
// Five passes, `level` 4 to 0, each starting from the one before. Blocks are 128, 64, 32, 16 and 16
// pixels; the output's top left `ceil(size / block)` texels are written.
// t0 the newest luma, t1 the one before, t2 the pass before's output (level 4: anything),
// t3 the last picture's output of `fill` (with FG_LAST, else anything).

float middleOf3(float a, float b, float c) { return max(min(a, b), min(max(a, b), c)); }

float middleOf5(float a, float b, float c, float d, float e) {
    return middleOf3(a, max(min(b, c), min(d, e)), min(max(b, c), max(d, e)));
}

#define newest in0
#define before in1
#define coarser in2
#define last in3

float blockAt(uint l) { return l == 0 ? 16.0 : 8.0 * exp2(float(l)); }

// The mean difference over a block's 64 samples, in luma codes of 255, for four vectors at once.
float4 differences(float2 middle, float spacing, float4 vx, float4 vy) {
    float2 texel = 1.0 / size;
    float4 sum = 0;
    for (int y = 0; y < 8; y++) {
        for (int x = 0; x < 8; x++) {
            float2 p = middle + (float2(x, y) - 3.5) * spacing;
            float n = newest.SampleLevel(smp, p * texel, level).r;
            float4 b;
            b.x = before.SampleLevel(smp, (p - float2(vx.x, vy.x)) * texel, level).r;
            b.y = before.SampleLevel(smp, (p - float2(vx.y, vy.y)) * texel, level).r;
            b.z = before.SampleLevel(smp, (p - float2(vx.z, vy.z)) * texel, level).r;
            b.w = before.SampleLevel(smp, (p - float2(vx.w, vy.w)) * texel, level).r;
            sum += abs(b - n);
        }
    }
    return sum * (255.0 / 64.0);
}

// The same at the coarsest level over every other sample, for its many vectors.
float4 coarsestDifferences(float2 middle, float spacing, float4 vx, float4 vy) {
    float2 texel = 1.0 / size;
    float4 sum = 0;
    for (int i = 0; i < 32; i++) {
        int y = i / 4;
        float2 p = middle + (float2(i % 4 * 2 + (y & 1), y) - 3.5) * spacing;
        float n = newest.SampleLevel(smp, p * texel, 4).r;
        float4 b;
        b.x = before.SampleLevel(smp, (p - float2(vx.x, vy.x)) * texel, 4).r;
        b.y = before.SampleLevel(smp, (p - float2(vx.y, vy.y)) * texel, 4).r;
        b.z = before.SampleLevel(smp, (p - float2(vx.z, vy.z)) * texel, 4).r;
        b.w = before.SampleLevel(smp, (p - float2(vx.w, vy.w)) * texel, 4).r;
        sum += abs(b - n);
    }
    return sum * (255.0 / 32.0);
}

void take(inout float3 best, float4 vx, float4 vy, float4 cost) {
    if (cost.x < best.z) best = float3(vx.x, vy.x, cost.x);
    if (cost.y < best.z) best = float3(vx.y, vy.y, cost.y);
    if (cost.z < best.z) best = float3(vx.z, vy.z, cost.z);
    if (cost.w < best.z) best = float3(vx.w, vy.w, cost.w);
}

// What a pixel away from the expected vector costs, in luma codes: decides where the picture is plain.
static const float STRAY = 0.015;
// How much smaller than the largest a picture is searched: its pixels are that much larger.
float scale() { return clamp(max(size.x, size.y) / 1920, 0.5, 1); }

float4 stray(float4 vx, float4 vy, float2 expected) {
    float4 dx = vx - expected.x, dy = vy - expected.y;
    return STRAY / scale() * sqrt(dx * dx + dy * dy);
}

[numthreads(8, 8, 1)]
void search(uint3 id : SV_DispatchThreadID) {
    float block = blockAt(level);
    float2 grid = ceil(size / block);
    if (any(float2(id.xy) >= grid)) return;
    float2 middle = (float2(id.xy) + 0.5) * block;
    float texel = exp2(float(level));
    float spacing = block / 8;
    float3 best = float3(0, 0, 1e6);
    int2 lastGrid = int2(blocks()) - 1;
    int2 here = min(int2(middle / BLOCK), lastGrid);
    float2 earlier = (flags & FG_LAST) != 0 ? last.Load(int3(here, 0)).xy : float2(0, 0);
    float2 expected = 0;
    if (level == 4) {
        expected = earlier;
        // Every shift up to 112 pixels aside and 80 up and down.
        for (int y = -5; y <= 5; y++) {
            for (int x = -7; x <= 8; x += 4) {
                float4 vx = (float(x) + float4(0, 1, 2, 3)) * texel;
                float4 vy = float(y) * texel;
                take(best, vx, vy, coarsestDifferences(middle, spacing, vx, vy) + stray(vx, vy, expected));
            }
        }
        float4 vx = float4(0, earlier.x, 0, 0), vy = float4(0, earlier.y, 0, 0);
        take(best, vx, vy, differences(middle, spacing, vx, vy) + stray(vx, vy, expected));
    } else {
        float coarse = blockAt(level + 1);
        int2 end = int2(ceil(size / coarse)) - 1;
        int2 above = int2(middle / coarse);
        // The nearest neighbour on each axis: the quarter of the coarser block this one is in.
        int2 near = coarse == block ? int2(1, 1) : int2(frac(middle / coarse) < 0.5 ? -1 : 1);
        float2 a = coarser.Load(int3(clamp(above, 0, end), 0)).xy;
        float2 b = coarser.Load(int3(clamp(above + int2(near.x, 0), 0, end), 0)).xy;
        float2 c = coarser.Load(int3(clamp(above + int2(0, near.y), 0, end), 0)).xy;
        float2 d = coarser.Load(int3(clamp(above + (level == 0 ? int2(-1, 0) : near), 0, end), 0)).xy;
        float2 e = coarser.Load(int3(clamp(above - int2(near.x, 0), 0, end), 0)).xy;
        float2 f = coarser.Load(int3(clamp(above - int2(0, near.y), 0, end), 0)).xy;
        if (level == 0) d = coarser.Load(int3(clamp(above + int2(-1, -1), 0, end), 0)).xy;
        // The middle of what is around, so a stray of the coarser pass does not hold on.
        expected = float2(middleOf5(a.x, b.x, c.x, e.x, f.x), middleOf5(a.y, b.y, c.y, e.y, f.y));
        float4 vx = float4(a.x, b.x, c.x, d.x), vy = float4(a.y, b.y, c.y, d.y);
        take(best, vx, vy, differences(middle, spacing, vx, vy) + stray(vx, vy, expected));
        vx = float4(e.x, f.x, earlier.x, 0); vy = float4(e.y, f.y, earlier.y, 0);
        take(best, vx, vy, differences(middle, spacing, vx, vy) + stray(vx, vy, expected));
    }
    // Around the best one.
    float3 centre = best;
    float4 vx = centre.x + texel * float4(-1, 1, 0, 0), vy = centre.y + texel * float4(0, 0, -1, 1);
    take(best, vx, vy, differences(middle, spacing, vx, vy) + stray(vx, vy, expected));
    vx = centre.x + texel * float4(-1, 1, -1, 1); vy = centre.y + texel * float4(-1, -1, 1, 1);
    take(best, vx, vy, differences(middle, spacing, vx, vy) + stray(vx, vy, expected));
    if (level == 0) {
        // Between the pixels: half a pixel to each side, and where lines through them would meet.
        vx = best.x + float4(-0.5, 0.5, 0, 0); vy = best.y + float4(0, 0, -0.5, 0.5);
        float4 up = max(differences(middle, spacing, vx, vy) + stray(vx, vy, expected) - best.z, 0.001);
        best.xy += 0.25 * float2((up.x - up.y) / max(up.x, up.y), (up.z - up.w) / max(up.z, up.w));
    }
    result[id.xy] = float4(best.xy, 0, 0);
}
#undef newest
#undef before
#undef coarser
#undef last

// --- Check --------------------------------------------------------------------------------------

// `cells`: how much detail stood still and how much moved over the last three pictures, in cells of
// 8 pixels. t0 to t3 the lumas, the newest first; output ceil(size / 8), a group for each 2 x 2
// texels (more groups write nothing). A quarter of the pixels, staggered row by row, count for all.
groupshared float edge[324];
groupshared float moved[324];
groupshared uint stillCount[4];
groupshared uint movingCount[4];

[numthreads(8, 8, 1)]
void cells(uint3 group : SV_GroupID, uint index : SV_GroupIndex) {
    if (index < 4) { stillCount[index] = 0; movingCount[index] = 0; }
    // The group's 16 x 16 pixels and one around them, in squares of 2 x 2.
    for (uint i = index; i < 81; i += 64) {
        int2 corner = int2(i % 9, i / 9) * 2;
        float2 middle = float2(int2(group.xy) * 16 + corner) / size;
        float4 n = in0.Gather(smp, middle) * 255;
        float4 m = max(max(abs(n - in1.Gather(smp, middle) * 255), abs(n - in2.Gather(smp, middle) * 255)),
                       abs(n - in3.Gather(smp, middle) * 255));
        // Gathered as lower left, lower right, upper right, upper left.
        uint to = uint(corner.y * 18 + corner.x);
        edge[to] = n.w; edge[to + 1] = n.z; edge[to + 18] = n.x; edge[to + 19] = n.y;
        moved[to] = m.w; moved[to + 1] = m.z; moved[to + 18] = m.x; moved[to + 19] = m.y;
    }
    GroupMemoryBarrierWithGroupSync();
    uint2 local = uint2(index % 8, index / 8);
    uint cell = local.x / 4 + local.y / 4 * 2;
    uint first = local.y * 2 * 18 + local.x * 2 + (local.y & 1);
    float low = 255, high = 0, change = 0;
    for (uint y = 0; y < 3; y++) {
        for (uint x = 0; x < 3; x++) {
            uint from = first + y * 18 + x;
            low = min(low, edge[from]);
            high = max(high, edge[from]);
            change += moved[from];
        }
    }
    change /= 9;
    if (high - low > 20) {
        uint was;
        if (change < 5) InterlockedAdd(stillCount[cell], 1, was);
        else if (change >= 8.5) InterlockedAdd(movingCount[cell], 1, was);
    }
    GroupMemoryBarrierWithGroupSync();
    uint2 at = group.xy * 2 + uint2(index % 2, index / 2);
    if (index < 4 && all(float2(at) < ceil(size / CELL)))
        result[at] = float4(float(stillCount[index]) / 16, float(movingCount[index]) / 16, 0, 0);
}

// `hud`: what stands still while the picture around it moves, joined and grown a little. What was
// HUD stays it as long as its detail stands still, moving picture around it or not.
// t0 the cells, t1 the last picture's output (with FG_LAST, else anything); output ceil(size / 8),
// x 1 on the HUD.
groupshared float2 seen[324];
groupshared uint core[16];

[numthreads(8, 8, 1)]
void hud(uint3 group : SV_GroupID, uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex) {
    int2 end = int2(ceil(size / CELL)) - 1;
    int2 origin = int2(group.xy) * 8 - 5;
    uint i, y;
    for (i = index; i < 324; i += 64)
        seen[i] = in0.Load(int3(clamp(origin + int2(i % 18, i / 18), 0, end), 0)).rg;
    if (index < 16) core[index] = 0;
    GroupMemoryBarrierWithGroupSync();
    // One bit a cell, a row a number: set where still detail outweighs moving detail around it.
    for (i = index; i < 256; i += 64) {
        uint2 at = uint2(i % 16, i / 16);
        float2 sum = 0;
        for (y = 0; y < 3; y++) {
            uint first = (at.y + y) * 18 + at.x;
            sum += seen[first] + seen[first + 1] + seen[first + 2];
        }
        sum /= 9;
        bool on = sum.x > 0.10 && sum.x > 1.2 * sum.y;
        if (!on && (flags & FG_LAST) != 0 && sum.x > 0.05 && sum.x > 0.8 * sum.y)
            on = in1.Load(int3(clamp(origin + 1 + int2(at), 0, end), 0)).r > 0.5;
        uint was;
        if (on) InterlockedOr(core[at.y], 1u << at.x, was);
    }
    GroupMemoryBarrierWithGroupSync();
    if (any(int2(id.xy) > end)) return;
    // Closed by two cells: grown (`wide`), then only what is grown all around stays.
    uint2 local = uint2(index % 8, index / 8);
    uint all = 31;
    for (y = 2; y < 7; y++) {
        uint wide = 0;
        for (i = 0; i < 5; i++) wide |= core[local.y + y - 2 + i] >> local.x;
        wide = wide | (wide << 1) | (wide << 2) | (wide >> 1) | (wide >> 2);
        all &= wide >> 2;
    }
    result[id.xy] = float4(all == 31 ? 1 : 0, 0, 0, 0);
}

// `middle`: the middle vector of the picture, which is the camera's. t0 the search's vectors,
// t1 the HUD; output 1 x 1, one group. xy the vector. A quarter of the blocks, staggered, tell it.
groupshared uint acrossCount[256];
groupshared uint downCount[256];
groupshared uint total;
groupshared int sumX;
groupshared int sumY;
groupshared uint sumCount;
groupshared float2 found;

[numthreads(64, 1, 1)]
void middle(uint index : SV_GroupIndex) {
    uint i;
    uint wasU;
    int wasI;
    uint2 grid = uint2(blocks());
    // Pairs of columns, and every other row.
    uint2 some = max(grid / 2, 1);
    uint count = some.x * some.y;
    for (i = index; i < 256; i += 64) { acrossCount[i] = 0; downCount[i] = 0; }
    if (index == 0) { total = 0; sumX = 0; sumY = 0; sumCount = 0; }
    GroupMemoryBarrierWithGroupSync();
    for (i = index; i < count; i += 64) {
        int2 at = int2(i % some.x * 2 + (i / some.x & 1), i / some.x * 2);
        if (in1.Load(int3(at * 2, 0)).r > 0.5) continue;
        float2 v = in0.Load(int3(at, 0)).xy;
        uint2 bin = uint2(clamp(floor(v + 128.5), 0, 255));
        InterlockedAdd(acrossCount[bin.x], 1, wasU);
        InterlockedAdd(downCount[bin.y], 1, wasU);
        InterlockedAdd(total, 1, wasU);
    }
    GroupMemoryBarrierWithGroupSync();
    if (index == 0) {
        uint across = 0, down = 0;
        float2 at = 0;
        for (i = 0; i < 256; i++) {
            if (across * 2 < total) at.x = float(i) - 128;
            if (down * 2 < total) at.y = float(i) - 128;
            across += acrossCount[i];
            down += downCount[i];
        }
        found = at;
    }
    GroupMemoryBarrierWithGroupSync();
    for (i = index; i < count; i += 64) {
        int2 at = int2(i % some.x * 2 + (i / some.x & 1), i / some.x * 2);
        float2 v = in0.Load(int3(at, 0)).xy;
        if (any(abs(v - found) > 1.5) || in1.Load(int3(at * 2, 0)).r > 0.5) continue;
        InterlockedAdd(sumX, int(round(v.x * 64)), wasI);
        InterlockedAdd(sumY, int(round(v.y * 64)), wasI);
        InterlockedAdd(sumCount, 1, wasU);
    }
    GroupMemoryBarrierWithGroupSync();
    if (index == 0) {
        float2 mean = sumCount > 0 ? float2(sumX, sumY) / 64 / float(sumCount) : found;
        result[uint2(0, 0)] = float4(mean, 0, 0);
    }
}

// `fill`: each block's vector less its strays, and under the HUD those from around it.
// t0 the search's vectors, t1 the HUD, t2 the middle vector; output ceil(size / 16).
bool onHud(int2 block) {
    int3 at = int3(block * 2, 0);
    return max(max(in1.Load(at).r, in1.Load(at + int3(1, 0, 0)).r),
               max(in1.Load(at + int3(0, 1, 0)).r, in1.Load(at + int3(1, 1, 0)).r)) > 0.5;
}

[numthreads(8, 8, 1)]
void fill(uint3 id : SV_DispatchThreadID) {
    int2 end = int2(blocks()) - 1;
    if (any(int2(id.xy) > end)) return;
    int2 at = int2(id.xy);
    if (!onHud(at)) {
        // The middle of the block and its four neighbours, each axis on its own.
        float2 v[5];
        v[0] = in0.Load(int3(at, 0)).xy;
        v[1] = in0.Load(int3(max(at - int2(1, 0), 0), 0)).xy;
        v[2] = in0.Load(int3(min(at + int2(1, 0), end), 0)).xy;
        v[3] = in0.Load(int3(max(at - int2(0, 1), 0), 0)).xy;
        v[4] = in0.Load(int3(min(at + int2(0, 1), end), 0)).xy;
        float2 m = float2(middleOf5(v[0].x, v[1].x, v[2].x, v[3].x, v[4].x),
                          middleOf5(v[0].y, v[1].y, v[2].y, v[3].y, v[4].y));
#ifndef VULKAN
        // A repeating pattern can match a whole tile away. Keep the previous
        // motion (the camera on the first pair) where it still predicts the detail.
        if ((flags & FG_DRIVER_GRID) != 0) {
            float2 prior = (flags & FG_LAST) != 0 ? in5.Load(int3(at, 0)).xy : in2.Load(int3(0, 0, 0)).xy;
            if (any(abs(m - prior) > 2)) {
                float error = 0, low = 1, high = 0;
                for (int j = 0; j < 5; j++) {
                    for (int i = 0; i < 5; i++) {
                        float2 p = (float2(at) + 0.5) * BLOCK + float2(i - 2, j - 2) * 7;
                        float a = in3.SampleLevel(smp, (p - prior) / size, 1).r;
                        float b = in4.SampleLevel(smp, p / size, 1).r;
                        error += abs(a - b);
                        low = min(low, a);
                        high = max(high, a);
                    }
                }
                if (high - low > 0.1 && error < 25 * 0.25 / 255) m = prior;
            }
        }
#endif
        result[id.xy] = float4(m, 0, 0);
        return;
    }
    float3 sum = 0;
    for (int y = -4; y <= 4; y++) {
        for (int x = -4; x <= 4; x++) {
            int2 p = clamp(at + int2(x, y), 0, end);
            if (onHud(p)) continue;
            sum += float3(in0.Load(int3(p, 0)).xy, 1) / float(1 + x * x + y * y);
        }
    }
    float2 around = in2.Load(int3(0, 0, 0)).xy;
    result[id.xy] = float4((sum.xy + around * 0.02) / (sum.z + 0.02), 0, 0);
}

// `errors`: how far each block is from the picture before, held (x) and moved by the vectors (y),
// and how much the block varies in itself (z), in luma codes. t0 the newest luma, t1 the one
// before, t2 the filled vectors; output ceil(size / 16). A quarter of the pixels, staggered row by
// row, decide the same as all of them do.
[numthreads(8, 8, 1)]
void errors(uint3 id : SV_DispatchThreadID) {
    float2 grid = blocks();
    if (any(float2(id.xy) >= grid)) return;
    float3 sum = 0;
    float mean = in0.SampleLevel(smp, (float2(id.xy) + 0.5) * BLOCK / size, 4).r;
    // Every fourth pixel, no two of them side by side.
    for (int y = 0; y < 8; y++) {
        for (int x = 0; x < 8; x++) {
            float2 p = min(float2(id.xy) * BLOCK + float2(x * 2 + (y & 1), y * 2 + (x & 1)) + 0.5, size - 0.5);
            float2 v = in2.SampleLevel(smp, p / (grid * BLOCK), 0).xy;
            float n = in0.SampleLevel(smp, p / size, 0).r;
            sum.x += abs(n - in1.SampleLevel(smp, p / size, 0).r);
            sum.y += abs(n - in1.SampleLevel(smp, (p - v) / size, 0).r);
            sum.z += abs(n - mean);
        }
    }
    result[id.xy] = float4(sum * (255.0 / 64.0), 0);
}

// `gate`: whether a block's vectors explained the newest picture clearly better than holding the
// one before, and go on from the last picture's. t0 the errors, t1 the filled vectors, t2 the last
// picture's (with FG_LAST, else anything); output ceil(size / 16), x 1 where it may move, y 1 where
// it must not, neither where the picture is too plain to tell.
[numthreads(8, 8, 1)]
void gate(uint3 id : SV_DispatchThreadID) {
    int2 end = int2(blocks()) - 1;
    if (any(int2(id.xy) > end)) return;
    float3 e = 0;
    for (int y = -1; y <= 1; y++)
        for (int x = -1; x <= 1; x++)
            e += in0.Load(int3(clamp(int2(id.xy) + int2(x, y), 0, end), 0)).xyz;
    e /= 9;
    bool yes = e.y < 0.75 * e.x && e.x - e.y > 0.6 && e.y < 0.9 * e.z;
    bool no = !yes && e.x > 1.0;
    if ((flags & FG_LAST) != 0) {
        float2 v = in1.Load(int3(id.xy, 0)).xy;
        float2 from = float2(id.xy) + 0.5 - v / BLOCK;
        float2 u = in2.SampleLevel(smp, from / float2(end + 1), 0).xy;
        if (length(v - u) > 4 * scale() + 0.8 * length(v)) { yes = false; no = true; }
    }
    result[id.xy] = float4(yes ? 1 : 0, no ? 1 : 0, 0, 0);
}

// `compare`: whether the newest picture shows anything the one before did not, or is the same sent again
// (`frame_gen/repeats.rs`). t0 the errors, t1 the gate; output 1 x 1, one group: x the share of the
// blocks that differ by more than coding noise, y of those the vectors explained.
static const float NOISE = 6;
groupshared uint differing;
groupshared uint explained;

[numthreads(64, 1, 1)]
void compare(uint index : SV_GroupIndex) {
    uint2 grid = uint2(blocks());
    uint count = grid.x * grid.y;
    if (index == 0) { differing = 0; explained = 0; }
    GroupMemoryBarrierWithGroupSync();
    for (uint i = index; i < count; i += 64) {
        int3 at = int3(i % grid.x, i / grid.x, 0);
        uint was;
        if (in0.Load(at).x > NOISE) InterlockedAdd(differing, 1, was);
        if (in1.Load(at).x > 0.5) InterlockedAdd(explained, 1, was);
    }
    GroupMemoryBarrierWithGroupSync();
    if (index == 0) result[uint2(0, 0)] = float4(float2(differing, explained) / float(count), 0, 0);
}

// `finish`: what the draw function reads. t0 the filled vectors, t1 the gate, t2 the middle vector;
// output ceil(size / 16), xy the vector in fractions of the picture, z how much of it counted.
[numthreads(8, 8, 1)]
void finish(uint3 id : SV_DispatchThreadID) {
    int2 end = int2(blocks()) - 1;
    if (any(int2(id.xy) > end)) return;
    uint yes[9], no[9];
    int x, y;
    for (y = 0; y < 9; y++) {
        yes[y] = 0;
        no[y] = 0;
        for (x = 0; x < 9; x++) {
            float2 g = in1.Load(int3(clamp(int2(id.xy) + int2(x, y) - 4, 0, end), 0)).xy;
            if (g.x > 0.5) yes[y] |= 1u << x;
            if (g.y > 0.5) no[y] |= 1u << x;
        }
    }
    // Most of those of the 25 around that can tell decide, then the edges are softened.
    static const float soft[5] = { 0.0545, 0.2442, 0.4026, 0.2442, 0.0545 };
    float weight = 0;
    for (y = 0; y < 5; y++) {
        for (x = 0; x < 5; x++) {
            uint a = 0, b = 0;
            for (int k = 0; k < 5; k++) {
                a += countbits((yes[y + k] >> x) & 31u);
                b += countbits((no[y + k] >> x) & 31u);
            }
            if (a > b && a > 3) weight += soft[x] * soft[y];
        }
    }
    float2 v = in0.Load(int3(id.xy, 0)).xy;
    if ((flags & FG_LESS_CAMERA) != 0) v -= in2.Load(int3(0, 0, 0)).xy;
    result[id.xy] = float4(v * weight / size, weight, 0);
}
