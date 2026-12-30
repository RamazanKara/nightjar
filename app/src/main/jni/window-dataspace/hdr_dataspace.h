// Android's HDR buffer tags, independent of the NDK for host tests.
#pragma once

#include <algorithm>
#include <cstdint>
#include <string>

namespace nwds {

// ADataSpace fields. MediaCodec can produce full or limited YUV. The Vulkan
// sampler expands the range and the RGB swapchain carries full-range values.
constexpr int32_t kStandardMask = 63 << 16;
constexpr int32_t kTransferMask = 31 << 22;
constexpr int32_t kRangeMask = 7 << 27;
constexpr int32_t kLimited = 2 << 27;

inline bool hdrMismatch(int32_t value, int32_t expected, bool window) {
    if (value <= 0) return false;
    const int standard = value & kStandardMask;
    const int transfer = value & kTransferMask;
    // Ignore unspecified fields, legacy tags and unknown vendor encodings.
    if (standard == 0 || standard > (11 << 16) || transfer == 0 || transfer > (8 << 22)) return false;
    return standard != (expected & kStandardMask) || transfer != (expected & kTransferMask) ||
           (window && (value & kRangeMask) == kLimited);
}

inline std::string dataspaceName(int32_t value) {
    if (value < 0) return "unavailable";
    if (value == 0) return "unknown";
    const int standard = (value & kStandardMask) >> 16;
    const int transfer = (value & kTransferMask) >> 22;
    const int range = (value & kRangeMask) >> 27;
    std::string result = standard == 6 ? "BT.2020" : standard == 1 ? "BT.709" : "standard " + std::to_string(standard);
    result += transfer == 7 ? " PQ" : transfer == 8 ? " HLG" : transfer == 2 ? " sRGB" :
              transfer == 3 ? " SDR" : " transfer " + std::to_string(transfer);
    return result + (range == 1 ? " full" : range == 2 ? " limited" : " range " + std::to_string(range));
}

// Sample newly presented pictures, never a repeated frame. Require consecutive
// disagreements of the window so a format transition, a single stale frame or
// missing NDK support cannot by itself trigger a restart. Vulkan reads the
// decoder's pictures and not their tag, which some decoders set wrong: it is
// only reported.
struct HdrDataspaces {
    // The pacer may still hold SDR pictures when the HDR swapchain is created.
    int64_t sinceNs = 0;
    int32_t input = -1, output = -1;
    int outputMisses = 0;
    int skip = 0;
    bool inputMiss = false;
    bool sampled = false;
    bool decoderWindow = false;
    enum Retry { kNone, kAccepted, kRefused } retry = kNone;

    bool due(int64_t arrivalNs) {
        if (arrivalNs < sinceNs) return false;
        if (skip == 0) return true;
        --skip;
        return false;
    }

    bool mismatch() const { return outputMisses >= 3; }

    void sample(int32_t in, int32_t out, int32_t expected, bool fromWindow = false) {
        sampled = true;
        decoderWindow = fromWindow;
        input = in;
        output = out;
        inputMiss = hdrMismatch(in, expected, false);
        outputMisses = hdrMismatch(out, expected, true) ? std::min(outputMisses + 1, 3) : 0;
        // Clear a recovered mismatch before the next Java poll. In steady
        // state, read only once per 120 new pictures outside the queue lock.
        skip = outputMisses ? 0 : 119;
    }

    std::string report() const {
        if (!sampled) return {};
        return std::string(" | Vulkan dataspace: decoder ") + (decoderWindow ? "window " : "image ") +
               dataspaceName(input) + (inputMiss ? " mismatch" : "") +
               ", window " + dataspaceName(output) + (outputMisses ? " mismatch" : "") +
               (retry == kAccepted ? " (retry accepted)" : retry == kRefused ? " (retry refused)" : "") +
               (mismatch() ? ", confirmed" : "");
    }
};

}  // namespace nwds
