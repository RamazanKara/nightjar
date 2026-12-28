// The layer's buffers go round and never run out for good, whatever the compositor answers.
#include "../../main/jni/pyrowave-renderer/direct_buffers.h"

#include <cassert>
#include <cstdint>
#include <map>
#include <vector>

static constexpr int64_t ms = 1'000'000;

// Fences by number: a missing one is still pending, and each is closed exactly once.
struct Fences {
    struct State {
        std::map<int, int64_t> signalled;
        std::map<int, int> closed;
    };
    State *state = nullptr;
    int64_t signalNs(int fd) const {
        assert(state->closed.count(fd) == 0);
        const auto found = state->signalled.find(fd);
        return found == state->signalled.end() ? -1 : found->second;
    }
    void close(int fd) { assert(++state->closed[fd] == 1); }
};
using Buffers = PyroDirectBuffers<Fences>;

static Buffers::Picture picture(int64_t ptsUs) {
    Buffers::Picture made;
    made.ptsUs = ptsUs;
    return made;
}

static std::vector<std::pair<int64_t, int64_t>> collect(Buffers &buffers, int64_t nowNs) {
    std::vector<std::pair<int64_t, int64_t>> shown;
    buffers.collect(nowNs, [&](const Buffers::Picture &seen, int64_t ns) { shown.emplace_back(seen.ptsUs, ns); });
    return shown;
}

static void buffersGoRoundOnceTheDisplayLetGo() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    assert(buffers.take(ms) == -1 && buffers.count() == 0);
    buffers.add();
    buffers.add();
    const int first = buffers.take(2 * ms);
    const auto one = buffers.handOver(first, picture(1), 2 * ms);
    assert(one.before == -1);
    const int second = buffers.take(3 * ms);
    assert(second != first);
    const auto two = buffers.handOver(second, picture(2), 3 * ms);
    assert(two.before == first);
    assert(buffers.take(4 * ms) == -1);

    // The first picture's answer returns no buffer. The second's returns the first's, still being read.
    buffers.answered(one, -1, 10);
    assert(buffers.take(5 * ms) == -1);
    buffers.answered(two, 20, 11);
    assert(buffers.take(6 * ms) == -1);
    state.signalled[20] = 0;
    assert(buffers.take(7 * ms) == first && state.closed[20] == 1);
    assert(!buffers.stuck(4 * ms + Buffers::STUCK_NS));
}

static void aBufferIsHeldForGoodOnlyUntilTheLayerIsGivenUp() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    buffers.add();
    buffers.handOver(buffers.take(ms), picture(1), ms);
    assert(buffers.take(10 * ms) == -1);
    assert(!buffers.stuck(10 * ms + Buffers::STUCK_NS - 1));
    assert(buffers.stuck(10 * ms + Buffers::STUCK_NS));
    // Room for more until MAX, and no further
    for (int i = 0; i < 8; ++i) buffers.add();
    assert(buffers.count() == Buffers::MAX && !buffers.canGrow());
    assert(buffers.take(11 * ms) >= 0 && !buffers.stuck(11 * ms + Buffers::STUCK_NS));
}

// After a pause of the network four pictures wait for their refresh. The next still finds a buffer, beside
// the one on the display and the one it is just letting go of.
static void aBunchOfPicturesFindsRoom() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    const auto take = [&] {
        const int index = buffers.take(ms);
        if (index >= 0 || !buffers.canGrow()) return index;
        buffers.add();
        return buffers.take(ms);
    };
    for (int i = 0; i < 6; ++i) {
        const int index = take();
        assert(index >= 0 && buffers.count() == i + 1);
        const auto handed = buffers.handOver(index, picture(i + 1), ms);
        if (i < 2) buffers.answered(handed, i == 0 ? -1 : 20, -1);
    }
    const int seventh = take();
    assert(seventh >= 0);
    buffers.handOver(seventh, picture(7), ms);
    assert(take() == -1);
    state.signalled[20] = 0;
    assert(take() == 0 && buffers.count() == 7);
}

static void picturesAreReportedInTurnWithTheTimeTheyWereSeen() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    std::vector<Buffers::Handed> handed;
    for (int i = 0; i < 4; ++i) {
        buffers.add();
        handed.push_back(buffers.handOver(buffers.take(ms), picture(i + 1), ms));
    }
    assert(buffers.pending());
    for (int i = 0; i < 3; ++i) buffers.answered(handed[size_t(i)], -1, 30 + i);
    assert(collect(buffers, 2 * ms).empty());
    // The second was replaced before its refresh: the third was shown there.
    state.signalled[30] = 8 * ms;
    state.signalled[31] = 16 * ms;
    state.signalled[32] = 16 * ms;
    const auto shown = collect(buffers, 20 * ms);
    assert(shown.size() == 2 && shown[0] == std::make_pair(int64_t(1), 8 * ms) &&
           shown[1] == std::make_pair(int64_t(3), 16 * ms));
    assert(buffers.pending());

    // The compositor never answers the last: it is forgotten, and a late answer still closes its fences.
    assert(collect(buffers, ms + Buffers::FORGET_NS).empty() && !buffers.pending());
    buffers.answered(handed[3], 40, 41);
    assert(state.closed[41] == 1);
    state.signalled[40] = 0;
    for (int i = 0; i < 3; ++i) assert(buffers.take(ms) >= 0);  // The third is the one it came with
    assert(state.closed[40] == 1);
}

static void aFenceWithoutATimeCountsAsNotMeasured() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    buffers.add();
    buffers.add();
    const auto one = buffers.handOver(buffers.take(ms), picture(1), ms);
    buffers.answered(one, 50, -1);  // A first picture has no buffer before it; its fence is closed all the same
    assert(state.closed[50] == 1);
    const auto two = buffers.handOver(buffers.take(ms), picture(2), ms);
    buffers.answered(two, -1, 51);
    state.signalled[51] = 0;
    assert(collect(buffers, 2 * ms).empty() && !buffers.pending() && state.closed[51] == 1);
}

static void whatIsLeftIsClosedWithIt() {
    Fences::State state;
    {
        Buffers buffers(Fences{&state});
        buffers.add();
        buffers.add();
        const auto one = buffers.handOver(buffers.take(ms), picture(1), ms);
        const auto two = buffers.handOver(buffers.take(ms), picture(2), ms);
        buffers.answered(one, -1, 60);
        buffers.answered(two, 61, 62);
    }
    assert(state.closed[60] == 1 && state.closed[61] == 1 && state.closed[62] == 1);
}

static void itGoesOnWithTheBuffersItGot() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    for (int i = 0; i < Buffers::FIRST; ++i) buffers.add();
    assert(buffers.canGrow());
    buffers.keepCount();
    assert(!buffers.canGrow() && buffers.count() == Buffers::FIRST);
    assert(buffers.take(ms) == 0);
}

int main() {
    itGoesOnWithTheBuffersItGot();
    buffersGoRoundOnceTheDisplayLetGo();
    aBufferIsHeldForGoodOnlyUntilTheLayerIsGivenUp();
    aBunchOfPicturesFindsRoom();
    picturesAreReportedInTurnWithTheTimeTheyWereSeen();
    aFenceWithoutATimeCountsAsNotMeasured();
    whatIsLeftIsClosedWithIt();
}
