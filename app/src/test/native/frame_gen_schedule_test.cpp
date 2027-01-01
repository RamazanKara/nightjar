#undef NDEBUG
#include <cassert>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <vector>

#include "../../main/jni/frame_gen/schedule.h"

// What the PC sent again, as repeats.rs keeps it, but for its guess about the next picture
struct FrameGenRepeats {
    struct Picture {
        uint32_t number;
        bool again;
    };
    std::vector<Picture> pictures;

    size_t run() const {
        size_t run = 0;
        while (run < pictures.size() && pictures[pictures.size() - 1 - run].again) run++;
        return run;
    }
    size_t longest() const {
        size_t run = 0, longest = 0;
        for (const Picture& picture : pictures) {
            if (!picture.again && run > longest) longest = run;
            run = picture.again ? run + 1 : 0;
        }
        return longest;
    }
};

using framegen::CostGuard;
using framegen::FillSchedule;

namespace {

constexpr int64_t kMs = 1'000'000;
constexpr int64_t kPeriod60 = 16'666'667;
constexpr int64_t kRefresh120 = 8'333'333;

// As the contract in Rust (client/protocol/engine/src/frame_gen.rs), whose own tests hold it
float phase(int64_t sinceNs, int64_t periodNs) {
    if (periodNs <= 0) return 0.0f;
    const float p = static_cast<float>(sinceNs) / static_cast<float>(periodNs);
    return p < 0.1f ? 0.0f : std::fmin(p, 1.0f);
}

int32_t worthIt(float fps, float hz) { return hz >= fps * 1.45f ? 1 : 0; }

// Whether the next picture is expected to be a repeat: the tests say
bool gExpects = false;
int gRepeats = 0;

FrameGenRepeats* repeatsNew() { gRepeats++; return new FrameGenRepeats; }
void repeatsFree(FrameGenRepeats* repeats) { gRepeats--; delete repeats; }
int32_t repeatsExpects(const FrameGenRepeats*, uint32_t) { return gExpects ? 1 : 0; }
void repeatsCame(FrameGenRepeats* repeats, uint32_t number, uint32_t, int32_t again) {
    repeats->pictures.push_back({number, again != 0});
}
void repeatsTold(FrameGenRepeats* repeats, uint32_t number, int32_t again) {
    for (auto& picture : repeats->pictures) if (picture.number == number) picture.again = again != 0;
}
int32_t repeatsGoOn(const FrameGenRepeats* repeats) { return repeats->run() <= repeats->longest() ? 1 : 0; }
int32_t repeatsAny(const FrameGenRepeats* repeats) { return repeats->longest() > 0 ? 1 : 0; }
int32_t isNew(float differ, float moved) { return differ > 0.002f || moved > 0.002f ? 1 : 0; }

const FrameGenApi kApi {FRAME_GEN_API_VERSION, nullptr, phase, worthIt, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, repeatsNew,
                        repeatsFree, repeatsExpects, repeatsCame, repeatsTold, repeatsGoOn, repeatsAny, isNew, nullptr, []() -> int32_t { return 1; }};

// The stream's picture `number`, new unless it is `again`
void comes(FillSchedule& fill, int64_t number, int64_t ptsNs, int64_t shownNs, bool again = false) {
    fill.onPicture(number, ptsNs, shownNs, 0, again);
}

bool near(float a, float b) { return std::fabs(a - b) < 0.01f; }

FillSchedule at60(int64_t* vsync) {
    FillSchedule fill(&kApi);
    for (int i = 0; i < 6; i++) {
        *vsync = 1000 * kMs + i * kPeriod60;
        comes(fill, i + 1, 5000 * kMs + i * kPeriod60, *vsync);
    }
    return fill;
}

void aRefreshBetweenTwoPicturesIsFilledHalfway() {
    int64_t vsync = 0;
    FillSchedule fill = at60(&vsync);
    assert(!fill.fills(vsync, kRefresh120) && fill.phaseAt(vsync) == 0.0f);
    assert(fill.fills(vsync + kRefresh120, kRefresh120));
    assert(near(fill.phaseAt(vsync + kRefresh120), 0.5f));
    fill.onDrawn(0.5f);
    assert(!fill.fills(vsync + kRefresh120, kRefresh120));
    // The next picture starts over
    comes(fill, 7, 5000 * kMs + 6 * kPeriod60, vsync + kPeriod60);
    assert(fill.fills(vsync + kPeriod60 + kRefresh120, kRefresh120));
}

void nothingIsFilledWithoutRoomOrMotion() {
    int64_t vsync = 0;
    FillSchedule fill = at60(&vsync);
    // 60 pictures a second on a 60 Hz screen
    assert(!fill.fills(vsync + kPeriod60, kPeriod60));
    // One picture says nothing about motion
    FillSchedule fresh(&kApi);
    comes(fresh, 1, 5000 * kMs, vsync);
    assert(!fresh.fills(vsync + kRefresh120, kRefresh120));
    // Nor do two with a pause between them
    comes(fresh, 2, 5400 * kMs, vsync + 400 * kMs);
    assert(!fresh.fills(vsync + 408 * kMs, kRefresh120));
}

void aMissingPictureMovesOnOnceThenTheRealOneComesBack() {
    int64_t vsync = 0;
    FillSchedule fill = at60(&vsync);
    assert(fill.fills(vsync + 2 * kRefresh120, kRefresh120));
    assert(near(fill.phaseAt(vsync + 2 * kRefresh120), 1.0f));
    fill.onDrawn(1.0f);
    // No further
    assert(!fill.fills(vsync + 4 * kRefresh120, kRefresh120));
    // A cover weight change needs this refresh even at a fixed phase.
    assert(fill.fills(vsync + 4 * kRefresh120, kRefresh120, true));
    assert(!fill.fills(vsync + 4 * kRefresh120, kPeriod60, true));
    assert(fill.pending(vsync + 4 * kRefresh120));
    // The view stopped: it ends where it is, not where it would have gone
    const int64_t later = vsync + 7 * kRefresh120;
    assert(fill.fills(later, kRefresh120) && fill.phaseAt(later) == 0.0f);
    fill.onDrawn(0.0f);
    assert(!fill.fills(later + kRefresh120, kRefresh120));
    assert(!fill.pending(later + kRefresh120));
}

void theRealPictureComesBackAtAnyRate() {
    int64_t vsync = 0;
    FillSchedule fill = at60(&vsync);
    fill.onDrawn(0.5f);
    // The screen went to 60 Hz meanwhile
    const int64_t later = vsync + 4 * kPeriod60;
    assert(fill.fills(later, kPeriod60) && fill.phaseAt(later) == 0.0f);
}


void unevenPicturesUseTheirOwnPeriod() {
    int64_t vsync = 0;
    FillSchedule fill = at60(&vsync);
    // One was lost: the vectors span two periods, so a refresh is a quarter of them
    vsync += 2 * kPeriod60;
    comes(fill, 8, 5000 * kMs + 7 * kPeriod60, vsync);
    assert(fill.fills(vsync + kRefresh120, kRefresh120));
    assert(near(fill.phaseAt(vsync + kRefresh120), 0.25f));
    // The rate is still the usual one
    assert(fill.typicalPeriodNs() == kPeriod60);
}

// Plays a game's pictures as the stream has them: `news` says of each whether it is new, over and
// over. Every refresh's phase in `on`, with the first draw of each repeat expected or not.
std::vector<float> play(FillSchedule& fill, const std::vector<bool>& news, int pictures, int refreshes, bool expected) {
    std::vector<float> on;
    int64_t shown = 1000 * kMs;
    const int64_t refresh = kPeriod60 / refreshes;
    for (int n = 0; n < pictures; n++, shown += kPeriod60) {
        const bool again = n > 0 && !news[size_t(n) % news.size()];
        gExpects = again && expected && fill.repeats();
        const bool taken = fill.expectsAgain(0);
        const float first = taken ? fill.phaseAt(shown) : 0.0f;
        comes(fill, n + 1, 5000 * kMs + n * kPeriod60, shown, taken);
        fill.onDrawn(first);
        on.push_back(first);
        fill.told(n + 1, again);
        for (int r = 1; r < refreshes; r++) {
            const int64_t at = shown + r * refresh;
            if (fill.fills(at, refresh)) fill.onDrawn(fill.phaseAt(at));
            on.push_back(fill.phaseAt(at));
        }
    }
    gExpects = false;
    return on;
}

void halfTheStreamsRateMovesOnOverItsRepeats() {
    FillSchedule fill(&kApi);
    const std::vector<float> on = play(fill, {true, false}, 40, 2, true);
    for (size_t i = 24; i + 4 <= on.size(); i += 4) {
        assert(on[i] == 0.0f && near(on[i + 1], 0.25f) && near(on[i + 2], 0.5f) && near(on[i + 3], 0.75f));
    }
    assert(fill.repeats());
    // The one held is the last new one
    assert(fill.held() == 39);
}

void aScreenWithTheStreamsRateMovesTheRepeatsOn() {
    FillSchedule fill(&kApi);
    const std::vector<float> on = play(fill, {true, false}, 40, 1, true);
    for (size_t i = 24; i + 2 <= on.size(); i += 2) assert(on[i] == 0.0f && near(on[i + 1], 0.5f));
}

void aSteadyGameKeepsItsOwnTime() {
    // 40 in 60: new, new, again. The pictures are 17 and 33 ms apart in turns, the game's 25
    FillSchedule fill(&kApi);
    const std::vector<float> on = play(fill, {true, true, false}, 60, 1, true);
    for (size_t i = 30; i + 3 <= on.size(); i += 3) {
        assert(on[i] == 0.0f && on[i + 1] == 0.0f && near(on[i + 2], 2.0f / 3.0f));
    }
}

void aRepeatNobodyExpectedGoesOnOnceItIsKnown() {
    FillSchedule fill(&kApi);
    const std::vector<float> on = play(fill, {true, false}, 40, 2, false);
    // Drawn as it came, then on from where the game is
    for (size_t i = 24; i + 4 <= on.size(); i += 4) assert(on[i + 2] == 0.0f && near(on[i + 3], 0.75f));
}

void aNewPictureTakenForARepeatIsHeld() {
    FillSchedule fill(&kApi);
    play(fill, {true, false}, 40, 2, true);
    gExpects = true;
    const int64_t shown = 1000 * kMs + 40 * kPeriod60;
    assert(fill.expectsAgain(0));
    comes(fill, 41, 5000 * kMs + 40 * kPeriod60, shown, true);
    assert(fill.held() == 39);
    fill.told(41, false);
    gExpects = false;
    assert(fill.held() == 41 && fill.phaseAt(shown) == 0.0f);
    assert(near(fill.phaseAt(shown + kRefresh120), 0.25f));
    // An answer that came too late changes nothing
    fill.told(40, false);
    assert(fill.held() == 41);
}

void aViewThatStopsStandsStill() {
    int64_t vsync = 0;
    FillSchedule fill = at60(&vsync);
    assert(fill.fills(vsync + kRefresh120, kRefresh120));
    fill.onDrawn(0.5f);
    // The first repeat of a stream without any
    comes(fill, 7, 5000 * kMs + 6 * kPeriod60, vsync + kPeriod60);
    fill.told(7, true);
    assert(!fill.repeats() && fill.phaseAt(vsync + kPeriod60 + kRefresh120) == 0.0f);
    assert(!fill.fills(vsync + kPeriod60 + kRefresh120, kRefresh120));
}



void onlySecondsOfTooMuchWorkCount() {
    CostGuard guard;
    int64_t now = 0;
    for (int i = 0; i < 600; i++, now += kPeriod60) assert(!guard.tooMuch(now, 1500'000, kRefresh120));
    // More than the self-test allows, and the real picture still has its time
    for (int i = 0; i < 600; i++, now += kPeriod60) assert(!guard.tooMuch(now, 5500'000, kRefresh120));
    // A second of it is a hitch
    for (int i = 0; i < 60; i++, now += kPeriod60) assert(!guard.tooMuch(now, 6 * kMs, kRefresh120));
    for (int i = 0; i < 60; i++, now += kPeriod60) assert(!guard.tooMuch(now, 1500'000, kRefresh120));
    bool off = false;
    const int64_t from = now;
    for (; !off && now < from + 20'000 * kMs; now += kPeriod60) off = guard.tooMuch(now, 6 * kMs, kRefresh120);
    assert(off && now - from >= 4000 * kMs && now - from < 5000 * kMs);
    // On a fast screen it is half the refresh
    CostGuard fast;
    for (int i = 0; i < 600; i++, now += kPeriod60) assert(!fast.tooMuch(now, 2 * kMs, kRefresh120 / 2));
    off = false;
    for (int i = 0; !off && i < 600; i++, now += kPeriod60) off = fast.tooMuch(now, 2200'000, kRefresh120 / 2);
    assert(off);
}

// 60 fps have the same time for a search on every screen; fewer pictures have more
void aFasterScreenLeavesASearchNoLessTime() {
    FillSchedule schedule(&kApi);
    // The first two are further apart: nothing is said before the rate is known, and then the right one
    int64_t at = 0;
    for (int64_t n = 1; n <= 10; n++) {
        at += n <= 3 ? 3 * kPeriod60 : kPeriod60;
        schedule.onPicture(n, at, at, 0, false);
        assert(schedule.searchTimeNs(kRefresh120) == (n <= 5 ? 0 : kRefresh120));
    }
    for (const int64_t refresh : {kRefresh120, kRefresh120 * 120 / 144, kRefresh120 * 120 / 165, kRefresh120 / 2}) {
        assert(schedule.searchTimeNs(refresh) == std::max(refresh, kPeriod60 / 2));
        CostGuard guard;
        for (int64_t n = 0; n < 600; n++) assert(!guard.tooMuch(n * kPeriod60, 5500'000, schedule.searchTimeNs(refresh)));
    }
    assert(schedule.searchTimeNs(kPeriod60) == kPeriod60);
}

void aStampBeforeTheOneItFollowsIsNoTime() {
    constexpr uint64_t kMask = (uint64_t(1) << 48) - 1;
    assert(framegen::ticksBetween(1000, 1500, kMask) == 500);
    assert(framegen::ticksBetween(kMask - 99, 400, kMask) == 500);  // wrapped
    assert(framegen::ticksBetween(1500, 1499, kMask) == 0);
    assert(framegen::ticksBetween(1, 0, ~uint64_t(0)) == 0);
}

void lowerQuartileIgnoresContentionSpikesWithoutHidingSlowGpus() {
    assert(framegen::lowerQuartileNs({}) == 0);
    assert(framegen::lowerQuartileNs({1'500'000}) == 1'500'000);
    // Six samples with one low outlier and three decode-contention spikes: 25th percentile picks
    // the second fastest, avoiding both a freak low sample and one-sided preemption inflation.
    assert(framegen::lowerQuartileNs({2'400'000, 1'520'000, 2'100'000, 1'480'000, 1'750'000, 1'550'000}) == 1'520'000);
    // Four samples (e.g. timeCheck / shader): picks the second fastest (lower median), resisting
    // up to two contention spikes while still ignoring a single low outlier.
    assert(framegen::lowerQuartileNs({460'000, 1'200'000, 440'000, 900'000}) == 460'000);
    // Uniformly slow GPU still reports its real slow cost.
    assert(framegen::lowerQuartileNs({3'900'000, 4'050'000, 4'000'000, 4'100'000, 4'200'000, 4'500'000}) == 4'000'000);
}

}  // namespace

int main() {
    {
        int64_t vsync = 0;
        FillSchedule fill = at60(&vsync);
        assert(fill.adjacentPair());
        comes(fill, 7, 5000 * kMs + 6 * kPeriod60, vsync + kPeriod60, true);
        assert(!fill.adjacentPair());
        comes(fill, 8, 5000 * kMs + 7 * kPeriod60, vsync + 2 * kPeriod60);
        assert(!fill.adjacentPair());
        comes(fill, 9, 5000 * kMs + 8 * kPeriod60, vsync + 3 * kPeriod60);
        assert(fill.adjacentPair());
    }
    aRefreshBetweenTwoPicturesIsFilledHalfway();
    nothingIsFilledWithoutRoomOrMotion();
    aMissingPictureMovesOnOnceThenTheRealOneComesBack();
    theRealPictureComesBackAtAnyRate();
    unevenPicturesUseTheirOwnPeriod();
    halfTheStreamsRateMovesOnOverItsRepeats();
    aScreenWithTheStreamsRateMovesTheRepeatsOn();
    aSteadyGameKeepsItsOwnTime();
    aRepeatNobodyExpectedGoesOnOnceItIsKnown();
    aNewPictureTakenForARepeatIsHeld();
    aViewThatStopsStandsStill();
    onlySecondsOfTooMuchWorkCount();
    aFasterScreenLeavesASearchNoLessTime();
    aStampBeforeTheOneItFollowsIsNoTime();
    lowerQuartileIgnoresContentionSpikesWithoutHidingSlowGpus();
    assert(gRepeats == 0);
    return 0;
}
