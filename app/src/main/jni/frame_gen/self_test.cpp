#include "self_test.h"

#include <dlfcn.h>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace framegen {

namespace {

constexpr uint32_t blocks(uint32_t pixels) { return (pixels + FRAME_GEN_BLOCK - 1) / FRAME_GEN_BLOCK; }

// The scored blocks end a block and a margin before the test picture's edge: a picture may be a
// little smaller than that.
bool fits(Size size, Size tile) { return size.width * 20 >= tile.width * 19 && size.height * 12 >= tile.height * 11; }

// One edge of a smaller picture's pixel in the test picture's, and how much of each of them it covers.
struct Span {
    uint32_t first = 0;
    std::vector<float> shares;
};

std::vector<Span> spans(uint32_t from, uint32_t to) {
    std::vector<Span> all(to);
    for (uint32_t i = 0; i < to; ++i) {
        const float start = float(i) * float(from) / float(to), end = float(i + 1) * float(from) / float(to);
        all[i].first = uint32_t(start);
        for (uint32_t at = all[i].first; at < from && float(at) < end; ++at) {
            const float share = std::min(end, float(at + 1)) - std::max(start, float(at));
            all[i].shares.push_back(share * float(to) / float(from));
        }
    }
    return all;
}

// Every pixel the mean of those it covers, as the luma pass makes a stream's picture smaller.
std::vector<uint8_t> shrunk(const std::vector<uint8_t>& picture, Size to) {
    const std::vector<Span> across = spans(FRAME_GEN_TEST_WIDTH, to.width), down = spans(FRAME_GEN_TEST_HEIGHT, to.height);
    std::vector<uint8_t> out;
    out.reserve(size_t(to.width) * to.height);
    for (const Span& rows : down) {
        for (const Span& columns : across) {
            float sum = 0.0f;
            for (size_t y = 0; y < rows.shares.size(); ++y) {
                const uint8_t* row = &picture[(rows.first + y) * FRAME_GEN_TEST_WIDTH + columns.first];
                for (size_t x = 0; x < columns.shares.size(); ++x) sum += float(row[x]) * rows.shares[y] * columns.shares[x];
            }
            out.push_back(uint8_t(std::min(sum + 0.5f, 255.0f)));
        }
    }
    return out;
}

std::vector<uint8_t> tiled(const std::vector<uint8_t>& tile, Size of, Size size) {
    std::vector<uint8_t> out(size_t(size.width) * size.height);
    for (uint32_t y = 0; y < size.height; ++y) {
        const uint8_t* from = &tile[size_t(y % of.height) * of.width];
        for (uint32_t x = 0; x < size.width; x += of.width) {
            memcpy(&out[size_t(y) * size.width + x], from, std::min(of.width, size.width - x));
        }
    }
    return out;
}

// From Android 8 on, so looked up
std::shared_ptr<AHardwareBuffer> allocateBuffer(const AHardwareBuffer_Desc& desc) {
    void* library = dlopen("libnativewindow.so", RTLD_NOW);
    if (!library) return nullptr;
    const auto allocate = reinterpret_cast<int (*)(const AHardwareBuffer_Desc*, AHardwareBuffer**)>(
            dlsym(library, "AHardwareBuffer_allocate"));
    const auto release = reinterpret_cast<void (*)(AHardwareBuffer*)>(dlsym(library, "AHardwareBuffer_release"));
    AHardwareBuffer* made = nullptr;
    if (!allocate || !release || allocate(&desc, &made) != 0) return nullptr;
    return std::shared_ptr<AHardwareBuffer>(made, release);
}

}  // namespace

bool tileTestPictures(const FrameGenApi* api, Size size, Size first, TestPictures* out) {
    const uint32_t at[2] = {size.width, size.height}, whole[2] = {first.width, first.height};
    uint32_t made[2] = {};
    api->test_size(at, whole, made);
    out->size = size;
    out->tile = {made[0], made[1]};
    if (made[0] == 0 || made[1] == 0 || !fits(size, out->tile)) return false;
    const size_t bytes = size_t(FRAME_GEN_TEST_WIDTH) * FRAME_GEN_TEST_HEIGHT;
    std::vector<uint8_t> previous(bytes), newest(bytes);
    if (!api->test_pictures(previous.data(), newest.data(), bytes)) return false;
    out->previous = tiled(shrunk(previous, out->tile), out->tile, size);
    out->newest = tiled(shrunk(newest, out->tile), out->tile, size);
    return true;
}

bool tileDriverPictures(const FrameGenApi* api, Size size, Size first, TestPictures* out) {
    return tileTestPictures(api, size, size, out) || tileTestPictures(api, size, first, out);
}

// Of the first tile, the only one sure to begin with a block
float scoreTiled(const FrameGenApi* api, const std::vector<float>& vectors, const TestPictures& pictures) {
    const uint32_t across = blocks(pictures.size.width), columns = blocks(pictures.tile.width),
                   rows = blocks(pictures.tile.height);
    // What lies past the picture's edge is not scored
    std::vector<float> scored(size_t(columns) * rows * 2);
    for (uint32_t y = 0; y < std::min(rows, blocks(pictures.size.height)); ++y) {
        for (uint32_t x = 0; x < std::min(columns, across); ++x) {
            const size_t from = (size_t(y) * across + x) * 2, to = (size_t(y) * columns + x) * 2;
            if (from + 1 >= vectors.size()) return 0.0f;
            scored[to] = vectors[from];
            scored[to + 1] = vectors[from + 1];
        }
    }
    return api->score(scored.data(), scored.size() / 2, pictures.tile.width, pictures.tile.height);
}

std::shared_ptr<AHardwareBuffer> drawnPicture(uint32_t width, uint32_t height) {
    AHardwareBuffer_Desc desc {};
    desc.width = width;
    desc.height = height;
    desc.layers = 1;
    desc.format = AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM;
    desc.usage = AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_GPU_COLOR_OUTPUT;
    return allocateBuffer(desc);
}

std::shared_ptr<AHardwareBuffer> decodedPicture(const std::vector<uint8_t>& luma, uint32_t width, uint32_t height) {
    // Android 10's, looked up: the app is built for older ones too
    void* library = dlopen("libnativewindow.so", RTLD_NOW);
    if (!library) return nullptr;
    const auto lockPlanes =
            reinterpret_cast<int (*)(AHardwareBuffer*, uint64_t, int32_t, const ARect*, AHardwareBuffer_Planes*)>(
                    dlsym(library, "AHardwareBuffer_lockPlanes"));
    const auto unlock =
            reinterpret_cast<int (*)(AHardwareBuffer*, int32_t*)>(dlsym(library, "AHardwareBuffer_unlock"));
    if (!lockPlanes || !unlock) return nullptr;
    AHardwareBuffer_Desc desc {};
    desc.width = width;
    desc.height = height;
    desc.layers = 1;
    desc.format = AHARDWAREBUFFER_FORMAT_Y8Cb8Cr8_420;
    desc.usage = AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN;
    std::shared_ptr<AHardwareBuffer> buffer = allocateBuffer(desc);
    AHardwareBuffer* made = buffer.get();
    if (!made) return nullptr;
    AHardwareBuffer_Planes planes {};
    if (lockPlanes(made, AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN, -1, nullptr, &planes) != 0) return nullptr;
    const bool usable = planes.planeCount == 3;
    for (uint32_t p = 0; usable && p < 3; ++p) {
        const AHardwareBuffer_Plane& plane = planes.planes[p];
        const uint32_t shift = p == 0 ? 0 : 1;
        for (uint32_t y = 0; y < height >> shift; ++y) {
            uint8_t* row = static_cast<uint8_t*>(plane.data) + size_t(y) * plane.rowStride;
            for (uint32_t x = 0; x < width >> shift; ++x) {
                row[size_t(x) * plane.pixelStride] = p == 0 ? luma[size_t(y) * width + x] : 128;
            }
        }
    }
    unlock(made, nullptr);
    return usable ? buffer : nullptr;
}

float halfToFloat(uint16_t half) {
    const int exponent = (half >> 10) & 31;
    const float fraction = static_cast<float>(half & 1023) / 1024.0f;
    const float value = exponent == 0 ? std::ldexp(fraction, -14)
                      : exponent == 31 ? NAN : std::ldexp(1.0f + fraction, exponent - 15);
    return half & 0x8000 ? -value : value;
}

}  // namespace framegen
