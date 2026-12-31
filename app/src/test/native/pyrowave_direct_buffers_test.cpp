// The layer's buffers go round and never run out for good, whatever the compositor answers.
#include "../../main/jni/pyrowave-renderer/direct_buffers.h"

#include <cassert>
#include <cstdint>
#include <map>
#include <vector>

static constexpr int64_t ms = 1'000'000;

static void onlyPendingLayerDrawsKeepTheImagesAlive() {
    struct Slot { int drawFence; bool directDraw; };
    Slot slots[] = {{0, true}, {1, false}, {2, true}};
    bool ready[] = {true, false, true};
    int polls[] = {0, 0, 0};
    const auto done = [&](int fence) { ++polls[fence]; return ready[fence]; };

    // The new window draw (1) is still in flight. Both earlier layer draws finished.
    assert(pyroDirectDrawsDone(slots, done));
    assert(polls[0] == 1 && polls[1] == 0 && polls[2] == 1);

    // The window has finished, but a draw into the old layer (2) has not.
    slots[0].directDraw = slots[2].directDraw = true;
    ready[1] = true;
    ready[2] = false;
    assert(!pyroDirectDrawsDone(slots, done));
    assert(!slots[0].directDraw && slots[2].directDraw);
    ready[0] = false;  // The retired slot is drawing into a window now.
    assert(!pyroDirectDrawsDone(slots, done));
    ready[2] = true;
    assert(pyroDirectDrawsDone(slots, done));
    assert(!slots[2].directDraw);
    assert(polls[0] == 2 && polls[1] == 0 && polls[2] == 4);
}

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
    assert(!buffers.stuck(4 * ms + Buffers::STUCK_NS, 0));
}

static void aBufferIsHeldForGoodOnlyUntilTheLayerIsGivenUp() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    buffers.add();
    buffers.handOver(buffers.take(ms), picture(1), ms);
    assert(buffers.take(10 * ms) == -1);
    assert(!buffers.stuck(10 * ms + Buffers::STUCK_NS - 1, 0));
    assert(buffers.stuck(10 * ms + Buffers::STUCK_NS, 0));
    // Room for more until MAX, and no further
    for (int i = 0; i < 8; ++i) buffers.add();
    assert(buffers.count() == Buffers::MAX && !buffers.canGrow());
    assert(buffers.take(11 * ms) >= 0 && !buffers.stuck(11 * ms + Buffers::STUCK_NS, 0));
}

// Another app is in front for a minute and nothing comes back. Back in view, the display has its half second again.
static void aHiddenWindowIsNotAStuckLayer() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    buffers.add();
    buffers.handOver(buffers.take(ms), picture(1), ms);
    for (int64_t now = 10; now < 60'000; now += 16) {
        assert(buffers.take(now * ms) == -1);
        assert(!buffers.stuck(now * ms, INT64_MAX));
    }
    const int64_t back = 62'000 * ms;
    assert(buffers.take(back) == -1 && !buffers.stuck(back, back));
    assert(!buffers.stuck(back + Buffers::STUCK_NS - 1, back));
    assert(buffers.stuck(back + Buffers::STUCK_NS, back));
}

// The last buffer went just before the player left, and nothing was drawn for the ten seconds away.
static void aWaitFromBeforeTheWindowWasHiddenStartsAnew() {
    Fences::State state;
    Buffers buffers(Fences{&state});
    buffers.add();
    buffers.handOver(buffers.take(ms), picture(1), ms);
    assert(buffers.take(2 * ms) == -1 && !buffers.stuck(2 * ms, 0));
    const int64_t back = 10'100 * ms, first = back + 8 * ms;
    assert(buffers.take(first) == -1 && !buffers.stuck(first, back));
    assert(!buffers.stuck(back + Buffers::STUCK_NS - 1, back));
    assert(buffers.stuck(back + Buffers::STUCK_NS, back));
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
    onlyPendingLayerDrawsKeepTheImagesAlive();
    itGoesOnWithTheBuffersItGot();
    buffersGoRoundOnceTheDisplayLetGo();
    aBufferIsHeldForGoodOnlyUntilTheLayerIsGivenUp();
    aHiddenWindowIsNotAStuckLayer();
    aWaitFromBeforeTheWindowWasHiddenStartsAnew();
    aBunchOfPicturesFindsRoom();
    picturesAreReportedInTurnWithTheTimeTheyWereSeen();
    aFenceWithoutATimeCountsAsNotMeasured();
    whatIsLeftIsClosedWithIt();
}
