// QcomMotion on a device, through buffers like a decoder's:
// qcom_motion_device_test <luma> <out> [<width> <height> of the searched size]
// <luma>: pairs of 1920x1080 pictures of luma, previous then newest. Writes each pair's vectors
// as pairs of floats in the contract's direction and unit.
#include "../qcom_motion.h"

#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>

namespace {
constexpr uint32_t kWidth = 1920, kHeight = 1080;

float half(uint16_t h) {
    const int exponent = (h >> 10) & 31;
    const float m = float(h & 1023) / 1024.0f;
    const float v = exponent == 0 ? std::ldexp(m, -14) : exponent == 31 ? NAN : std::ldexp(1.0f + m, exponent - 15);
    return h & 0x8000 ? -v : v;
}

AHardwareBuffer* picture(const uint8_t* luma) {
    AHardwareBuffer_Desc desc {};
    desc.width = kWidth;
    desc.height = kHeight;
    desc.layers = 1;
    desc.format = AHARDWAREBUFFER_FORMAT_Y8Cb8Cr8_420;
    desc.usage = AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN;
    AHardwareBuffer* buffer = nullptr;
    AHardwareBuffer_Planes planes {};
    if (AHardwareBuffer_allocate(&desc, &buffer) != 0 ||
            AHardwareBuffer_lockPlanes(buffer, AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN, -1, nullptr, &planes) != 0) return nullptr;
    for (uint32_t y = 0; y < kHeight; ++y) {
        uint8_t* row = static_cast<uint8_t*>(planes.planes[0].data) + y * planes.planes[0].rowStride;
        for (uint32_t x = 0; x < kWidth; ++x) row[x * planes.planes[0].pixelStride] = luma[y * kWidth + x];
    }
    for (int p = 1; p < 3; ++p) {
        for (uint32_t y = 0; y < kHeight / 2; ++y) {
            uint8_t* row = static_cast<uint8_t*>(planes.planes[p].data) + y * planes.planes[p].rowStride;
            for (uint32_t x = 0; x < kWidth / 2; ++x) row[x * planes.planes[p].pixelStride] = 128;
        }
    }
    AHardwareBuffer_unlock(buffer, nullptr);
    return buffer;
}

int64_t nowNs() {
    timespec t {};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return int64_t(t.tv_sec) * 1'000'000'000 + t.tv_nsec;
}
}  // namespace

int main(int argc, char** argv) {
    if (argc < 3) return 2;
    FILE* in = fopen(argv[1], "rb");
    FILE* out = fopen(argv[2], "wb");
    std::string why;
    const int64_t begun = nowNs();
    const uint32_t width = argc < 5 ? kWidth : uint32_t(atoi(argv[3])), height = argc < 5 ? kHeight : uint32_t(atoi(argv[4]));
    auto search = framegen::QcomMotion::create(width, height, framegen::PictureKind::Decoded, &why);
    if (!search) {
        printf("no search: %s\n", why.c_str());
        return 1;
    }
    printf("set up in %.1f ms\n", double(nowNs() - begun) / 1e6);
    std::vector<uint8_t> luma(size_t(kWidth) * kHeight);
    std::vector<AHardwareBuffer*> pictures;
    while (fread(luma.data(), 1, luma.size(), in) == luma.size()) pictures.push_back(picture(luma.data()));
    std::vector<double> took, pushed;
    int64_t id = 0;
    for (size_t pair = 0; pair + 1 < pictures.size(); pair += 2) {
        for (int round = 0; round < 30; ++round) {  // at 60 pictures a second, as a stream does
            framegen::SearchAnswer answer;
            for (int i = 0; i < 2; ++i) {
                framegen::SearchPicture p;
                p.buffer = pictures[pair + size_t(i)];
                p.id = ++id;
                const int64_t before = nowNs();
                search->push(p);
                pushed.push_back(double(nowNs() - before) / 1e6);
                usleep(16'667);
            }
            if (!search->latest(&answer) || answer.newestId != id || answer.previousId != id - 1) {
                printf("no answer for picture %lld: %s\n", static_cast<long long>(id), search->failure().c_str());
                return 1;
            }
            took.push_back(double(answer.tookNs) / 1e6);
            if (round != 29) continue;
            AHardwareBuffer_Desc desc {};
            AHardwareBuffer_describe(answer.buffer, &desc);
            void* data = nullptr;
            if (AHardwareBuffer_lock(answer.buffer, AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN, -1, nullptr, &data) != 0) return 1;
            for (uint32_t y = 0; y < answer.rows; ++y) {
                const uint16_t* row = static_cast<const uint16_t*>(data) + size_t(y) * desc.stride * 4;
                for (uint32_t x = 0; x < answer.columns; ++x) {
                    const float v[4] = {half(row[x * 4]) * framegen::kQcomToVector, half(row[x * 4 + 1]) * framegen::kQcomToVector, 0, 0};
                    fwrite(v, sizeof(v), 1, out);
                }
            }
            AHardwareBuffer_unlock(answer.buffer, nullptr);
        }
    }
    std::sort(took.begin(), took.end());
    std::sort(pushed.begin(), pushed.end());
    printf("luma and search, picture handed over to done: median %.2f p95 %.2f max %.2f ms (%zu)\n", took[took.size() / 2],
           took[took.size() * 95 / 100], took.back(), took.size());
    printf("handing a picture over: median %.4f max %.4f ms\n", pushed[pushed.size() / 2], pushed.back());
    fclose(out);
    return 0;
}
