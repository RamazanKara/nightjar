#undef NDEBUG
#include "../../main/jni/frame_gen/search_plan.h"

#include <cassert>
#include <functional>
#include <initializer_list>
#include <utility>

using framegen::SearchPlan;

namespace {

constexpr int kShader = FRAME_GEN_SEARCH_SHADER, kChip = FRAME_GEN_SEARCH_QUALCOMM, kNone = FRAME_GEN_SEARCH_NONE;
constexpr int kAutomatic = FRAME_GEN_METHOD_AUTOMATIC, kOwn = FRAME_GEN_METHOD_OWN, kByChip = FRAME_GEN_METHOD_CHIP;
constexpr int64_t kRefresh120 = 8'333'333;

// As the contract answers (client/protocol/client/src/frame_gen.rs), which has its own tests
int32_t wants(int32_t method, int32_t search) {
    return method == kAutomatic || (method == kOwn) == (search == kShader) ? 1 : 0;
}
int32_t choose(const FrameGenTrial* trials, size_t count, int64_t refreshNs, int32_t method) {
    const FrameGenTrial* best = nullptr;
    for (size_t i = 0; i < count; i++) {
        const FrameGenTrial& trial = trials[i];
        const bool byHand = method != kAutomatic && wants(method, trial.search);
        if (trial.right < 0.85f || trial.took_ns > refreshNs / (byHand ? 4 : 5)) continue;
        if (best && wants(method, best->search) > wants(method, trial.search)) continue;
        if (best && wants(method, best->search) == wants(method, trial.search) && best->took_ns <= trial.took_ns) continue;
        best = &trial;
    }
    return best ? best->search : kNone;
}

FrameGenApi api() {
    FrameGenApi table {};
    table.version = FRAME_GEN_API_VERSION;
    table.choose = choose;
    table.wants = wants;
    return table;
}
const FrameGenApi kApi = api();

// How long each search takes at each of three sizes, in microseconds; 0 for a wrong answer
struct Device {
    int shader[3];
    int chip[3];
    bool hasChip = true;
};
struct Found {
    int32_t search;
    size_t size;
    std::vector<std::pair<int, size_t>> tried;
    bool anyRight;
};

Found find(SearchPlan* plan, const Device& device, int32_t method) {
    Found found {};
    plan->begin(method);
    do {
        plan->setDriver(device.hasChip);
        for (int32_t search = plan->next(); search != kNone; search = plan->next()) {
            const int us = search == kShader ? device.shader[plan->size()] : device.chip[plan->size()];
            found.tried.push_back({search, plan->size()});
            plan->add({search, us > 0 ? 1.0f : 0.1f, int64_t(us) * 1000});
        }
        found.search = plan->chosen(kRefresh120);
        found.size = plan->size();
    } while (found.search == kNone && plan->advance());
    found.anyRight = plan->anyRight();
    return found;
}
Found find(const Device& device, int32_t method) {
    SearchPlan plan(&kApi, 3);
    return find(&plan, device, method);
}
using Tried = std::vector<std::pair<int, size_t>>;

// The Adreno 740's figures: ours only at the smallest size and only by hand, the chip's at the middle one
constexpr Device kAdreno {{6210, 2870, 1880}, {2300, 1250, 1100}};

void automaticAsksTheChipFirstAndDoesNotTestOursBesideIt() {
    const Found found = find(kAdreno, kAutomatic);
    assert(found.search == kChip && found.size == 1);
    assert((found.tried == Tried {{kChip, 0}, {kChip, 1}}));
}

void oursAskedForGoesDownTheSizesAndMayTakeAWholeQuarter() {
    const Found found = find(kAdreno, kOwn);
    assert(found.search == kShader && found.size == 2);
    assert((found.tried == Tried {{kShader, 0}, {kShader, 1}, {kShader, 2}}));
}

void whatIsTooSlowEverywhereGivesWayToTheOtherFromTheLargestSize() {
    const Device slowShader {{9000, 5000, 3000}, {2300, 1250, 1100}};
    Found found = find(slowShader, kOwn);
    assert(found.search == kChip && found.size == 1);
    const Device slowChip {{1500, 1000, 700}, {9000, 5000, 3000}};
    found = find(slowChip, kByChip);
    assert(found.search == kShader && found.size == 0);
    // It stands in with the margin: 1.9 ms would do by hand only
    found = find({{1900, 1900, 1900}, {9000, 5000, 3000}}, kByChip);
    assert(found.search == kNone && found.anyRight);
    // Nothing to stand in, and it ends
    found = find({{9000, 5000, 3000}, {}, false}, kOwn);
    assert(found.search == kNone && found.anyRight && found.tried.size() == 3);
}

void aWrongSearchGivesWayAtOnce() {
    Found found = find({{1500, 1000, 700}, {0, 0, 0}}, kByChip);
    assert(found.search == kShader && found.size == 0);
    assert((found.tried == Tried {{kChip, 0}, {kShader, 0}}));
    found = find({{1500, 1000, 700}, {}, false}, kByChip);
    assert(found.search == kShader && found.tried.size() == 1);
    found = find({{0, 0, 0}, {0, 0, 0}}, kAutomatic);
    assert(found.search == kNone && !found.anyRight && found.tried.size() == 2);
}

void aDriverThatFailedInTheStreamIsNotAskedAgain() {
    const Device device {{1500, 1000, 700}, {1000, 800, 600}};
    SearchPlan plan(&kApi, 3);
    assert(find(&plan, device, kAutomatic).search == kChip);
    plan.driverFailed();
    assert(plan.chosen(kRefresh120) == kNone && plan.next() == kShader);
    plan.add({kShader, 1.0f, 1500'000});
    assert(plan.chosen(kRefresh120) == kShader && plan.next() == kNone);
    assert(find(&plan, device, kByChip).search == kShader);
}

void aSlowerScreenLaterLeavesTheSmallerSizes() {
    SearchPlan plan(&kApi, 3);
    assert(find(&plan, kAdreno, kAutomatic).size == 1);
    assert(plan.canAdvance() && plan.advance() && plan.size() == 2);
    assert(plan.next() == kChip);
    plan.add({kChip, 1.0f, 1100'000});
    // Automatic has tried what there is
    assert(!plan.canAdvance() && !plan.advance());
}

}  // namespace

int main() {
    automaticAsksTheChipFirstAndDoesNotTestOursBesideIt();
    oursAskedForGoesDownTheSizesAndMayTakeAWholeQuarter();
    whatIsTooSlowEverywhereGivesWayToTheOtherFromTheLargestSize();
    aWrongSearchGivesWayAtOnce();
    aDriverThatFailedInTheStreamIsNotAskedAgain();
    aSlowerScreenLaterLeavesTheSmallerSizes();
    return 0;
}
