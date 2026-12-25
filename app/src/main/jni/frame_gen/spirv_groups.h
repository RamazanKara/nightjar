// SPDX-License-Identifier: GPL-3.0-only
// A shared pass with workgroups of another size, for one with few texels to write: a workgroup
// runs on a single core of the GPU, so all of a 9 x 5 grid in two groups of 8 x 8 keeps the rest idle.
#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace framegen {

// `words` with every LocalSize set to group x group x 1. Only for a shader that asks for nothing
// but gl_GlobalInvocationID and shares no memory in its group. Empty when it names no size.
inline std::vector<uint32_t> withGroups(const uint32_t* words, size_t bytes, uint32_t group) {
    constexpr uint32_t kExecutionMode = 16, kLocalSize = 17;
    std::vector<uint32_t> out(words, words + bytes / sizeof(uint32_t));
    bool named = false;
    for (size_t at = 5; at < out.size();) {
        const uint32_t length = out[at] >> 16;
        if (length == 0 || at + length > out.size()) return {};
        if ((out[at] & 0xFFFF) == kExecutionMode && length == 6 && out[at + 2] == kLocalSize) {
            out[at + 3] = out[at + 4] = group;
            out[at + 5] = 1;
            named = true;
        }
        at += length;
    }
    if (!named) out.clear();
    return out;
}

}  // namespace framegen
