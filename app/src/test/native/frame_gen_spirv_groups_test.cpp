#undef NDEBUG
#include "../../main/jni/frame_gen/spirv_groups.h"

#include <algorithm>
#include <cassert>
#include <fstream>
#include <iterator>
#include <string>

namespace {

// From client/, where scripts/test-native.sh runs
std::vector<uint32_t> read(const std::string& path) {
    std::ifstream in(path, std::ios::binary);
    const std::vector<char> bytes((std::istreambuf_iterator<char>(in)), {});
    assert(bytes.size() > 20 && bytes.size() % 4 == 0);
    std::vector<uint32_t> words(bytes.size() / 4);
    std::copy(bytes.begin(), bytes.end(), reinterpret_cast<char*>(words.data()));
    return words;
}

uint32_t count(const std::vector<uint32_t>& words, uint32_t op, uint32_t operand, uint32_t value) {
    uint32_t found = 0;
    for (size_t at = 5; at < words.size(); at += words[at] >> 16) {
        assert(words[at] >> 16);
        if ((words[at] & 0xFFFF) == op && (words[at] >> 16) > operand && words[at + operand] == value) ++found;
    }
    return found;
}

// The shared search, whose coarse levels run in small groups: only its size may differ, and only a
// shader that asks for nothing but its global place, with no memory of its group, may be changed so
void onlyTheSizeOfTheSearchsGroupsChanges() {
    const std::vector<uint32_t> search = read("protocol/desktop-media/src/frame_gen/search.spv");
    const std::vector<uint32_t> small = framegen::withGroups(search.data(), search.size() * 4, 2);
    assert(small.size() == search.size());
    size_t changed = 0;
    for (size_t i = 0; i < small.size(); ++i) changed += small[i] != search[i];
    assert(changed == 2);
    constexpr uint32_t kDecorate = 71, kBuiltIn = 11, kGlobalInvocationId = 28, kVariable = 59, kWorkgroup = 4;
    assert(count(search, kDecorate, 2, kBuiltIn) == 1);
    assert(count(search, kDecorate, 3, kGlobalInvocationId) == 1);
    assert(count(search, kVariable, 3, kWorkgroup) == 0);
}

void refusesWhatItCannotRead() {
    const uint32_t none[6] = {0x07230203, 0x10000, 0, 1, 0, 1u << 16};
    assert(framegen::withGroups(none, sizeof(none), 2).empty());
    const uint32_t broken[6] = {0x07230203, 0x10000, 0, 1, 0, 9u << 16 | 16};
    assert(framegen::withGroups(broken, sizeof(broken), 2).empty());
}

}  // namespace

int main() {
    onlyTheSizeOfTheSearchsGroupsChanges();
    refusesWhatItCannotRead();
}
