#pragma once
// Modified 2026-12-30 for RamazanKara/Rubylight to bound missing HDR light levels.

// The swapchain format and colour space the renderer presents in, and how HDR reaches the
// compositor. Values match VkFormat, VkColorSpaceKHR and ADataSpace, kept independent of the
// Vulkan and NDK headers so the host tests can run it (vulkan_renderer.cpp asserts them).

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <string>

namespace vkr {

constexpr int32_t kVkFormatR8G8B8A8Unorm = 37;
constexpr int32_t kVkFormatA2B10G10R10Unorm = 64;
constexpr int32_t kVkColorSpaceSrgbNonlinear = 0;
constexpr int32_t kVkColorSpaceHdr10St2084 = 1000104008;
constexpr int32_t kVkColorSpaceHdr10Hlg = 1000104010;
constexpr int32_t kDataspaceBt2020Pq = 163971072;
constexpr int32_t kDataspaceBt2020Hlg = 168165376;

// RendererConfig::hdrTransfer: the transfer of the stream's HDR
constexpr int kHdrTransferPq = 0;
constexpr int kHdrTransferHlg = 1;

struct OutputSurfaceFormat {
    int32_t format, colorSpace;
};

// Which step kept HDR out of the swapchain's colour space, for the swapchain line and the problem
// report: HDR still passes through when the window dataspace is then accepted
enum class HdrRefusal : int {
    kNone = 0,
    // No ten-bit format in the surface's list at all
    kNoTenBitFormat,
    // Ten-bit formats, but none in the stream's HDR colour space: only the window dataspace can
    // carry HDR (accepted, or refused and the picture is tone mapped)
    kNoHdrColorSpace,
};

struct OutputChoice {
    int32_t format = 0;
    int32_t colorSpace = kVkColorSpaceSrgbNonlinear;
    // The ADataSpace to set on the window after every swapchain (re)creation, 0 for none: the
    // swapchain's own colour space says SRGB, and the window says the picture is HDR
    int32_t dataspaceOverride = 0;
    // HDR the surface cannot take: the shader maps it to SDR
    bool toneMapToSdr = false;
    // kNone when HDR was in the swapchain's colour space; else the step that failed
    HdrRefusal hdrRefusal = HdrRefusal::kNone;
};

inline int32_t outputHdrColorSpace(int transfer) {
    return transfer == kHdrTransferHlg ? kVkColorSpaceHdr10Hlg : kVkColorSpaceHdr10St2084;
}

inline int32_t outputHdrDataspace(int transfer) {
    return transfer == kHdrTransferHlg ? kDataspaceBt2020Hlg : kDataspaceBt2020Pq;
}

// HDR is tried in this order, and the picture passes through unchanged in the first two:
// - a ten-bit format in the native HDR10_ST2084 or HDR10_HLG colour space, which the Android
//   loader lists from release 15 (with VK_EXT_swapchain_colorspace);
// - a ten-bit SRGB_NONLINEAR format with the window dataspace set to BT2020_PQ or BT2020_HLG, as
//   the loaders of releases 13 and 14 list no HDR colour space at all;
// - tone mapping to SDR on the best SDR format.
// Without HDR, a ten-bit stream gets a ten-bit SDR format where there is one. When nothing fits,
// the first listed format is used as it is (format stays 0 for an empty list). A choice that did
// not take HDR says in hdrRefusal which step failed, for the swapchain line and the problem report.
inline OutputChoice vkSelectOutput(const OutputSurfaceFormat* formats, size_t count, bool hdr, int transfer,
                                   bool tenBit) {
    auto has = [&](int32_t format, int32_t colorSpace) {
        for (size_t i = 0; i < count; ++i) {
            if (formats[i].format == format && formats[i].colorSpace == colorSpace) return true;
        }
        return false;
    };
    OutputChoice choice;
    if (hdr) {
        const int32_t colorSpace = outputHdrColorSpace(transfer);
        if (has(kVkFormatA2B10G10R10Unorm, colorSpace)) {
            choice.format = kVkFormatA2B10G10R10Unorm;
            choice.colorSpace = colorSpace;
            return choice;
        }
        bool tenBitListed = false;
        for (size_t i = 0; i < count; ++i) {
            if (formats[i].format == kVkFormatA2B10G10R10Unorm) tenBitListed = true;
        }
        if (tenBitListed && has(kVkFormatA2B10G10R10Unorm, kVkColorSpaceSrgbNonlinear)) {
            choice.format = kVkFormatA2B10G10R10Unorm;
            choice.dataspaceOverride = outputHdrDataspace(transfer);
            choice.hdrRefusal = HdrRefusal::kNoHdrColorSpace;
            return choice;
        }
        choice.hdrRefusal = tenBitListed ? HdrRefusal::kNoHdrColorSpace : HdrRefusal::kNoTenBitFormat;
        choice.toneMapToSdr = true;
    }
    if (tenBit && has(kVkFormatA2B10G10R10Unorm, kVkColorSpaceSrgbNonlinear)) {
        choice.format = kVkFormatA2B10G10R10Unorm;
    }
    else if (has(kVkFormatR8G8B8A8Unorm, kVkColorSpaceSrgbNonlinear)) {
        choice.format = kVkFormatR8G8B8A8Unorm;
    }
    else if (count > 0) {
        choice.format = formats[0].format;
        choice.colorSpace = formats[0].colorSpace;
    }
    return choice;
}

// What became of the static HDR10 metadata the PC sent with the picture
enum class HdrMetadataState : int {
    kNone = 0,     // The PC sent none, or no peak
    kGiven,        // Passed on
    kPlaceholder,  // Left out: a 10000 nit peak, from a host that does not know the display's
    kUnsupported,  // The driver has no VK_EXT_hdr_metadata
};

struct HdrLightLevels {
    float maxCll, maxFall;
};

// Windows can send zero for either light level. Some TVs (TCL C6K) wash out the picture
// with unknown levels. Use the mastering peak for missing values, keeping the average
// within the content peak without changing either level the host supplied.
inline HdrLightLevels hdrLightLevels(float peak, float maxCll, float maxFall) {
    if (maxCll == 0) maxCll = std::max(peak, maxFall);
    if (maxFall == 0) maxFall = std::min(peak, maxCll);
    return {maxCll, maxFall};
}

// What the problem report says about the static HDR10 metadata given with the picture, in nits: a
// screen tone maps by it, its black level included (nightjar#360). ownMaxCll and ownMaxFall mark
// the light levels the renderer supplied.
inline std::string hdrMetadataReport(HdrMetadataState state, float peak, float black, float maxCll, bool ownMaxCll,
                                     float maxFall, bool ownMaxFall) {
    switch (state) {
        case HdrMetadataState::kNone: return ", no HDR metadata from the PC";
        case HdrMetadataState::kPlaceholder: return ", placeholder HDR metadata left out";
        case HdrMetadataState::kUnsupported: return ", HDR metadata not supported here";
        case HdrMetadataState::kGiven: break;
    }
    char text[128];
    snprintf(text, sizeof(text), ", HDR metadata %.0f to %.4f nits, MaxCLL %.0f%s, MaxFALL %.0f%s",
             static_cast<double>(peak), static_cast<double>(black), static_cast<double>(maxCll),
             ownMaxCll ? " (ours)" : "", static_cast<double>(maxFall), ownMaxFall ? " (ours)" : "");
    return text;
}

}  // namespace vkr
