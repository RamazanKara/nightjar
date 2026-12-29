#include <algorithm>
#include <cassert>
#include <cstdint>
#include <deque>
#include <numeric>
#include <random>
#include <string>
#include <tuple>
#include <utility>
#include <vector>
#include "../../main/jni/vulkan/frame_pacer.cpp"

using namespace vkr;

namespace {

constexpr int64_t kStartNs = 1'000'000'000;
constexpr int64_t kMs = 1'000'000;
constexpr int64_t k60FpsNs = 16'666'667;

// What the renderer does with the pacer: a frame joins the queue when it arrives (the oldest is
// dropped past maxQueued()), and at each vsync onVsync picks the frame to show and drops those
// before it.
struct Run {
    std::string shown;              // per vsync: '#' where a frame went up, '.' where none did
    std::vector<int64_t> waitedNs;  // per frame shown: its vsync less its arrival
    std::vector<int> gaps;          // per frame shown after the first: vsyncs since the one before
    size_t mostWaiting = 0;         // frames left waiting after a vsync, from the second second on
    int skipped = 0;
    int overflowed = 0;

    size_t count(int gap) const { return static_cast<size_t>(std::count(gaps.begin(), gaps.end(), gap)); }
    int64_t mostWaitedNs() const { return *std::max_element(waitedNs.begin(), waitedNs.end()); }
    double meanWaitedNs() const {
        double sum = 0;
        for (int64_t waited : waitedNs) {
            sum += static_cast<double>(waited);
        }
        return sum / static_cast<double>(waitedNs.size());
    }
    // Frames that went up a vsync after the one before, having waited no more than limitNs: the early
    // turns, where a frame past the longest wait goes up for having waited
    size_t earlyTurns(int64_t limitNs) const {
        size_t turns = 0;
        for (size_t i = 0; i < gaps.size(); i++) {
            turns += gaps[i] == 1 && waitedNs[i + 1] <= limitNs ? 1 : 0;
        }
        return turns;
    }
};

Run run(PacingMode mode, int fps, int64_t periodNs, const std::vector<int64_t>& arrivalsNs, int vsyncs,
        bool adaptive = false) {
    FramePacer pacer(mode, fps, periodNs, JitterBuffer::Balanced);
    pacer.setAdaptiveRefresh(adaptive);
    std::deque<FrameTiming> queue;
    Run out;
    size_t next = 0;
    int lastShown = -1;
    for (int v = 0; v < vsyncs; v++) {
        const int64_t vsyncNs = kStartNs + v * periodNs;
        while (next < arrivalsNs.size() && arrivalsNs[next] <= vsyncNs) {
            FrameTiming timing;
            timing.arrivalNs = arrivalsNs[next++];
            pacer.onFrameArrived(timing);
            queue.push_back(timing);
            if (queue.size() > pacer.maxQueued()) {
                queue.pop_front();
                out.overflowed++;
            }
        }
        const std::vector<FrameTiming> waiting(queue.begin(), queue.end());
        const int choice = pacer.onVsync(vsyncNs, waiting.data(), waiting.size());
        if (choice >= 0) {
            out.skipped += choice;
            out.waitedNs.push_back(vsyncNs - queue[static_cast<size_t>(choice)].arrivalNs);
            queue.erase(queue.begin(), queue.begin() + choice + 1);
            if (lastShown >= 0) {
                out.gaps.push_back(v - lastShown);
            }
            lastShown = v;
        }
        out.shown += choice >= 0 ? '#' : '.';
        if (vsyncNs - kStartNs >= 1'000'000'000) {
            out.mostWaiting = std::max(out.mostWaiting, queue.size());
        }
    }
    return out;
}

// Frames a whole multiple of vsyncs apart, each 1 ms before its vsync, every other one a vsync early
// (bunched up behind the one before it).
std::vector<int64_t> bunched(int vsyncsPerFrame, int64_t periodNs, int frames) {
    std::vector<int64_t> arrivals;
    for (int i = 0; i < frames; i++) {
        arrivals.push_back(kStartNs + i * vsyncsPerFrame * periodNs - kMs - (i % 2 == 1 ? periodNs : 0));
    }
    return arrivals;
}

// The same numbers on every run
struct Random {
    uint64_t state;
    int64_t below(int64_t limit) {
        state = state * 6364136223846793005ULL + 1442695040888963407ULL;
        return static_cast<int64_t>((state >> 33) % static_cast<uint64_t>(limit));
    }
};

// 60 fps by the host's clock, the first frame aheadNs before the first vsync, each off by up to
// jitterNs either way (evenly spread).
std::vector<int64_t> at60Fps(int frames, int64_t aheadNs, int64_t jitterNs = 0, uint64_t seed = 1) {
    std::vector<int64_t> arrivals;
    Random random{seed};
    for (int i = 0; i < frames; i++) {
        const int64_t offsetNs = jitterNs > 0 ? random.below(2 * jitterNs + 1) - jitterNs : 0;
        arrivals.push_back(kStartNs - aheadNs + i * k60FpsNs + offsetNs);
    }
    return arrivals;
}

// One frame in a hundred held 20 to 60 ms, the frames behind it coming with it
std::vector<int64_t> withStalls(std::vector<int64_t> arrivals, uint64_t seed) {
    Random random{seed * 977};
    for (size_t i = 1; i < arrivals.size(); i++) {
        if (random.below(100) == 0) {
            arrivals[i] += 20 * kMs + random.below(40 * kMs);
        }
        arrivals[i] = std::max(arrivals[i], arrivals[i - 1]);
    }
    return arrivals;
}

// Smoothest and FPS-capped pacing on a refresh 2 to 4 times the stream's rate: a frame each turn, so
// a frame that comes a vsync early waits for its turn and every frame stays the same number of vsyncs.
void testWholeMultipleShowsAFrameEachTurn() {
    for (PacingMode mode : {PacingMode::Smoothness, PacingMode::CapFps}) {
        assert(run(mode, 60, 8'333'333, bunched(2, 8'333'333, 4), 8).shown == "#.#.#.#.");
        assert(run(mode, 60, 8'341'675, bunched(2, 8'341'675, 4), 8).shown == "#.#.#.#.");
        assert(run(mode, 40, 8'333'333, bunched(3, 8'333'333, 4), 12).shown == "#..#..#..#..");
        assert(run(mode, 30, 8'333'333, bunched(4, 8'333'333, 3), 12).shown == "#...#...#...");
    }
}

// Elsewhere each vsync with a frame waiting shows the oldest, as before: at the stream's rate, at a
// refresh that is no whole multiple of it, and for a stream faster than the screen.
void testOtherRefreshesShowAFrameEachVsync() {
    const std::vector<int64_t> burst = {kStartNs - 3 * kMs, kStartNs - 2 * kMs, kStartNs - kMs};
    for (PacingMode mode : {PacingMode::Smoothness, PacingMode::CapFps}) {
        assert(run(mode, 60, 16'666'667, burst, 5).shown == "###..");
        assert(run(mode, 60, 11'111'111, burst, 5).shown == "###..");
        assert(run(mode, 50, 8'333'333, burst, 5).shown == "###..");
        assert(run(mode, 120, 16'666'667, burst, 5).shown == "###..");
        // At a whole multiple they go up a turn apart: the first at once, and at the next turn the
        // second and third are both more than a stream frame old, so the second gives way to the third.
        const Run multiple = run(mode, 60, 8'333'333, burst, 5);
        assert(multiple.shown == "#.#..");
        assert(multiple.skipped == 1);
        // With VRR chosen or a screen that sets its own refresh nothing waits for a turn, as in MediaCodec.
        assert(run(mode, 60, 8'333'333, burst, 5, true).shown == "###..");
        assert(run(mode, 60, 8'333'333, bunched(2, 8'333'333, 4), 8, true).shown == "##..##..");
    }
}

// A frame that comes late goes up at the first vsync it is there for, and the turns count from it.
void testLateFrameStartsTheTurnsAgain() {
    const int64_t periodNs = 8'333'333;
    const std::vector<int64_t> arrivals = {kStartNs - kMs, kStartNs + 2 * periodNs - kMs, kStartNs + 5 * periodNs - kMs,
                                           kStartNs + 6 * periodNs - kMs, kStartNs + 8 * periodNs - kMs};
    assert(run(PacingMode::Smoothness, 60, periodNs, arrivals, 10).shown == "#.#..#.#.#");
}

// A burst settles back: frames 10 and 11 come late, with frame 12, 4 ms before a turn. Frame 10, the
// burst's oldest, goes up at once; at the next turn 11 and 12 are both more than a stream frame old, so
// 11 gives way to 12. The frames after it then wait a stream frame longer than before the burst, each
// more than a vsync at its turn, until after two seconds of that one goes up at the vsync before its
// turn, and after two more the next: two frames a vsync short, and the frames after them wait 4 ms
// again, as before the burst.
void testBurstSettlesBack() {
    const int64_t periodNs = 8'333'333;
    std::vector<int64_t> arrivals;
    for (int i = 0; i < 450; i++) {
        arrivals.push_back(kStartNs + 2 * i * periodNs - 4 * kMs);
    }
    arrivals[10] = arrivals[11] = arrivals[12];
    const Run out = run(PacingMode::Smoothness, 60, periodNs, arrivals, 900);
    assert(out.skipped == 1);
    assert(out.overflowed == 0);
    assert(out.waitedNs.size() == 449);
    assert(out.waitedNs[10] == 4 * kMs);
    assert(out.waitedNs[11] == 2 * periodNs + 4 * kMs);
    assert(out.mostWaitedNs() == 2 * periodNs + 4 * kMs);
    assert(out.count(6) == 1 && out.count(1) == 2 && out.count(2) == out.gaps.size() - 3);
    for (size_t i = out.waitedNs.size() - 120; i < out.waitedNs.size(); i++) {
        assert(out.waitedNs[i] == 4 * kMs);
    }
}

// A host a little faster than the screen, the case that overflowed: 60.000 fps on 119.88 Hz brings
// 0.06 frames a second more than turns of two vsyncs show, each a little earlier for its turn. Once
// frames have waited more than a vsync at their turn for two seconds, one goes up at the vsync before
// its turn instead, a single frame up a vsync short (13 in two minutes), so no frame is skipped, no
// backlog builds up and no frame waits as long as a stream frame. At 119.6 Hz, 3.3 ms a second, the
// turns move earlier every 2.5 s and still skip none; the moves take back about 4 ms a second at most.
void testFasterHostMovesTheTurnsEarlier() {
    const Run out = run(PacingMode::Smoothness, 60, 8'341'675, at60Fps(7200, kMs), 14'400);
    assert(out.skipped == 0);
    assert(out.overflowed == 0);
    assert(out.mostWaiting <= 1);
    assert(out.count(1) == 13 && out.count(2) == out.gaps.size() - 13);
    assert(out.mostWaitedNs() < k60FpsNs);

    const Run faster = run(PacingMode::Smoothness, 60, 8'361'204, at60Fps(7200, kMs), 14'400);
    assert(faster.skipped == 0);
    assert(faster.overflowed == 0);
    assert(faster.mostWaiting <= 1);
    assert(faster.count(1) >= 40 && faster.count(1) + faster.count(2) == faster.gaps.size());
    assert(faster.mostWaitedNs() < k60FpsNs + 2 * kMs);
}

// A host further ahead than those moves take back, within the half a hertz per multiple that holds
// frames for their turn (60.000 fps on 119.4 and 119.1 Hz): a frame waits at most two vsyncs past the
// first one it is there for, so once one has it goes up a vsync early, and none is skipped (7 and 24 in
// two minutes with the moves alone). The early turns still fire between those (56 of 70 and 53 of 106
// moves): their timer runs on through the others, and cleared at each it never reached two seconds,
// so frames waited 20.6 and 20.8 ms on average instead of 18.2 and 17.4.
void testMuchFasterHostSkipsNothing() {
    const std::vector<int64_t> periods = {8'375'209, 8'396'306};
    for (int64_t periodNs : periods) {
        const Run out = run(PacingMode::Smoothness, 60, periodNs, at60Fps(7200, kMs), 14'400);
        assert(out.skipped == 0);
        assert(out.overflowed == 0);
        assert(out.count(1) + out.count(2) == out.gaps.size());
        assert(out.mostWaitedNs() <= 3 * periodNs);
        assert(out.earlyTurns(2 * periodNs) >= 50);
        assert(out.meanWaitedNs() < 19e6);
    }
}

// After a stall the frames that come together wait no more than that either: of several that have
// waited two vsyncs past the first one they are there for, the newest goes up and the others give way.
// The turns alone left them waiting up to 33 ms.
void testStalledFramesWaitNoLongerThanTwoVsyncs() {
    const std::vector<int64_t> periods = {8'333'333, 8'341'675};
    for (int64_t periodNs : periods) {
        for (uint64_t seed : {7ULL, 8ULL, 9ULL}) {
            const std::vector<int64_t> arrivals = withStalls(at60Fps(7200, 4 * kMs, 2 * kMs, seed), seed);
            const Run out = run(PacingMode::Smoothness, 60, periodNs, arrivals, 14'400);
            assert(out.mostWaitedNs() <= 3 * periodNs);
        }
    }
}

// Frames up to 8 ms either side of their time skip none: at their turn the oldest goes up even when it
// is more than a stream frame old with the next frame already there, which jitter brings often. Only
// the first frame that comes late moves the turns, once, and on 119.88 Hz the moves earlier above.
void testJitterSkipsNothing() {
    for (uint64_t seed : {1ULL, 2ULL, 3ULL}) {
        const Run out = run(PacingMode::Smoothness, 60, 8'333'333, at60Fps(7200, 4 * kMs, 8 * kMs, seed), 14'400);
        assert(out.skipped == 0);
        assert(out.overflowed == 0);
        assert(out.count(2) + 1 >= out.gaps.size());

        const Run drifting =
                run(PacingMode::Smoothness, 60, 8'341'675, at60Fps(7200, 4 * kMs, 8 * kMs, seed), 14'400);
        assert(drifting.skipped == 0);
        assert(drifting.overflowed == 0);
        assert(drifting.count(1) <= 15 && drifting.count(1) + drifting.count(2) + 1 >= drifting.gaps.size());
    }
}

// Compare slot selection against a chronological full sort, including window wrap,
// a timeline restart, a cadence change and gaps exactly at and above twice the median.
void testSlotHistoryMatchesSortedWindow() {
    constexpr int64_t period = 8'000'000;
    FramePacer pacer(PacingMode::HostTimed, 60, period, JitterBuffer::Balanced);
    std::deque<int64_t> history;
    FrameTiming frame{};
    for (int i = 0; i < 500; ++i) {
        if (i == 0 || i == 217) {
            frame.hostPtsNs = kStartNs;
            history.clear();
        } else {
            const int64_t base = (i / 80 % 2 + 1) * period;
            const int64_t delta = i % 13 == 0 ? 2 * base + 1 : i % 7 == 0 ? 2 * base : base;
            frame.hostPtsNs += delta;
            history.push_back(delta);
            if (history.size() > 63) history.pop_front();
        }
        frame.arrivalNs = frame.hostPtsNs + kMs;
        pacer.onFrameArrived(frame);
        int64_t expected = 1;
        if (history.size() >= 8) {
            std::vector<int64_t> sorted(history.begin(), history.end());
            std::sort(sorted.begin(), sorted.end());
            const auto end = std::upper_bound(sorted.begin(), sorted.end(), 2 * sorted[sorted.size() / 2]);
            const int64_t mean = std::accumulate(sorted.begin(), end, int64_t{0}) / (end - sorted.begin());
            const int64_t nearest = (mean + period / 2) / period;
            if (std::llabs(mean - nearest * period) * 100 <= period * 15) expected = nearest;
        }
        assert(pacer.slotVsyncs() == expected);
    }
}

// The per-frame medians and percentiles go through the pacer's own scratch vectors, which stop
// growing once the sample windows are full.
void testScratchStopsGrowingAfterWarmUp() {
    const int64_t periodNs = 8'333'333;
    FramePacer pacer(PacingMode::HostTimed, 60, periodNs, JitterBuffer::Balanced);
    size_t warmCapacity = 0;
    std::deque<FrameTiming> queue;
    for (int v = 0; v < 6000; v++) {
        const int64_t vsyncNs = kStartNs + v * periodNs;
        if (v % 2 == 0) {
            FrameTiming timing;
            timing.hostPtsNs = (v / 2) * 2 * periodNs;
            timing.arrivalNs = vsyncNs - kMs;
            pacer.onFrameArrived(timing);
            FrameTiming partial = timing;
            int64_t offsetNs = 0;
            pacer.addReadyCost(2 * kMs + (v % 7) * 100'000);
            pacer.partialDeadlineOffsetNs(partial, &offsetNs);
            queue.push_back(timing);
        }
        const std::vector<FrameTiming> waiting(queue.begin(), queue.end());
        const int choice = pacer.onVsync(vsyncNs, waiting.data(), waiting.size());
        if (choice >= 0) {
            queue.erase(queue.begin(), queue.begin() + choice + 1);
        }
        while (queue.size() > pacer.maxQueued()) {
            queue.pop_front();
        }
        if (v == 3000) {
            warmCapacity = pacer.scratchCapacityForTest();
        }
    }
    assert(warmCapacity > 0);
    assert(pacer.scratchCapacityForTest() == warmCapacity);
}

// The period is refitted every few vsyncs, and at once when a callback comes off its place.
void testPeriodFitFollowsTheVsyncsWithGatedRefits() {
    const int64_t trueNs = 8'341'675;
    FramePacer pacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
    for (int v = 0; v < 600; v++) {
        pacer.onVsync(kStartNs + v * trueNs, nullptr, 0);
    }
    assert(std::llabs(pacer.vsyncPeriodNs() - trueNs) < 2'000);
    // A callback gap of three vsyncs leaves the index counting them
    int64_t at = kStartNs + 600 * trueNs;
    for (int v = 0; v < 100; v++) {
        at += (v == 50 ? 3 : 1) * trueNs;
        pacer.onVsync(at, nullptr, 0);
    }
    assert(std::llabs(pacer.vsyncPeriodNs() - trueNs) < 2'000);
}

// Crossing the exact 2% limit after a long stable run (including a missed callback)
// must still infer a change as soon as the complete detector has enough evidence.
void testSteadyVsyncWindowKeepsTransitionHistory() {
    constexpr int64_t mode = 10'000'000;
    for (int direction : {-1, 1}) {
        FramePacer pacer(PacingMode::Balanced, 60, mode, JitterBuffer::Balanced);
        int64_t now = kStartNs;
        pacer.trackVsync(now);
        std::deque<int64_t> deltas;
        bool inferred = false;
        for (int i = 0; i < 400; ++i) {
            int64_t delta = mode + direction * (mode / 50 + (i >= 240 ? 1 : 0));
            if (i == 110) delta *= 2;
            deltas.push_back(delta);
            if (deltas.size() > 60) deltas.pop_front();
            const auto detected = FramePacer::detectCorroboratedPeriod(deltas, mode);
            now += delta;
            const bool changed = pacer.trackVsync(now);
            assert(changed == (detected > 0));
            if (changed) {
                assert(i >= 240);
                inferred = true;
                break;
            }
        }
        assert(inferred);
    }
}

// Balanced shows waiting frames in order at each stream-rate turn, jumping to the newest
// only once three are waiting, so a burst or a stream outpacing the display sheds its
// backlog instead of playing it stale, without discarding at matched rates (nightjar#334).
void testBalancedShowsNewestFrameOnBurstAndHighFps() {
    const int64_t period120Ns = 8'333'333;
    const std::vector<int64_t> burst = {kStartNs - 3 * kMs, kStartNs - kMs};
    const Run on120 = run(PacingMode::Balanced, 60, period120Ns, burst, 4);
    assert(on120.shown == "#.#.");
    assert(on120.skipped == 0);
    assert(on120.waitedNs.size() == 2 && on120.waitedNs[0] == 3 * kMs &&
           on120.waitedNs[1] == 2 * period120Ns + kMs);

    // 120 fps stream on 60 Hz display: Balanced drops the extra frame every refresh and shows the
    // newest arrival instead of falling a frame behind.
    std::vector<int64_t> stream120;
    for (int i = 0; i < 60; i++) {
        stream120.push_back(kStartNs - kMs + i * period120Ns);
    }
    const Run highFps = run(PacingMode::Balanced, 120, k60FpsNs, stream120, 30);
    assert(highFps.skipped >= 25);
    assert(highFps.mostWaiting == 0);
    assert(highFps.mostWaitedNs() <= 2 * kMs);
}

// At a matched stream/refresh rate the queue routinely holds two frames at a turn when
// arrivals bunch against the latch; Balanced must show both in order, skipping none
// (nightjar#334: newest-frame-picking dropped about a frame a second there).
void testBalancedSkipsNothingAtMatchedRate() {
    const Run out = run(PacingMode::Balanced, 60, k60FpsNs, bunched(1, k60FpsNs, 120), 240);
    assert(out.skipped == 0);
    assert(out.waitedNs.size() == 120);
}

// Smoothness on 1:1 (60 fps @ 60 Hz) and non-multiple (60 fps @ 90 Hz) displays catches up after
// a transient stall instead of locking 3-4 stale frames of backlog forever.
void testSmoothnessRecoversFromBurstOnOneToOneAndNonMultiple() {
    for (int64_t periodNs : {k60FpsNs, static_cast<int64_t>(11'111'111)}) {
        std::vector<int64_t> arrivals;
        for (int i = 0; i < 120; i++) {
            arrivals.push_back(kStartNs + i * k60FpsNs - 4 * kMs);
        }
        // Stall frames 10, 11, and 12 so they arrive together with frame 13.
        arrivals[10] = arrivals[11] = arrivals[12] = arrivals[13];
        const Run out = run(PacingMode::Smoothness, 60, periodNs, arrivals, 240);
        assert(out.skipped >= 1);
        assert(out.overflowed == 0);
        assert(out.mostWaiting <= 1);
        // Steady-state latency recovers back to the pre-stall wait.
        for (size_t i = out.waitedNs.size() - 30; i < out.waitedNs.size(); i++) {
            assert(out.waitedNs[i] <= periodNs + 4 * kMs);
        }
    }
}

// Most intervals in a sawtooth have exactly the wrong slope. Only the
// complete cycle measures the display clock, in either direction.
void testPeriodicRefreshInference() {
    for (int length = 3; length <= 60; ++length) {
        for (int amplitude : {-250'000, -150'000, 150'000, 250'000}) {
            FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
            int switches = 0;
            for (int i = -240; i <= 900; ++i) {
                const auto ns = std::llround(i * 1e9 / (i <= 0 ? 120 : 117));
                const int jitter = i <= 0 ? 0 : amplitude * (2 * (i % length) - length + 1) / (length - 1);
                switches += pacer.trackVsync(10'000'000'000LL + ns + jitter);
            }
            assert(switches == 1);
            assert(std::llabs(pacer.modePeriodNs() - 8'547'009) < 500);
            assert(!pacer.setVsyncPeriod(8'547'009, true));
        }
    }

    // A phase edge on the old clock must not admit a mixed window. The
    // leading 10 intervals at tick 47 still belong entirely to 120 Hz.
    for (int offset : {0, 1, 6, 12}) {
        FramePacer pacer(PacingMode::HostTimed, 60, 8'333'333, JitterBuffer::Balanced);
        int switches = 0;
        for (int i = -240; i <= 540; ++i) {
            const int jitter = (i + 240 + offset) % 24 >= 12 ? 250'000 : -250'000;
            const int64_t pts = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120 : 117));
            if (i > 0 && i % 2 == 0) {
                FrameTiming frame{pts - 20'000'000, pts - kMs, 0};
                pacer.onFrameArrived(frame);
            }
            if (pacer.trackVsync(pts + jitter)) {
                assert(i >= 50 && i <= 90);
                ++switches;
            }
        }
        assert(switches == 1 && pacer.phaseLocked());
        assert(std::llabs(pacer.modePeriodNs() - 8'547'009) < 500);
        assert(!pacer.setVsyncPeriod(8'547'009, true));
        assert(pacer.phaseLocked());
    }

    // Only the second switch should invalidate a learned HostTimed phase,
    // whether the ramp continues or stops before the fractional change.
    auto confirm = [](double hz, auto offset, int missed = 0, int change = 90,
                      int quantum = 1, int callback = 540) {
        FramePacer pacer(PacingMode::HostTimed, 60, k60FpsNs, JitterBuffer::Balanced);
        int switches = 0;
        int64_t pivot = 0;
        for (int i = -240; i <= callback; ++i) {
            if (missed && i == missed) continue;
            const double ns = i <= 0 ? i * 1e9 / 60
                : std::min(i, change) * 1e9 / 120 + std::max(i - change, 0) * 1e9 / hz;
            if (i > 0 && i % 2 == 0) {
                const int64_t pts = 10'000'000'000LL + std::llround(i * 1e9 / 120);
                FrameTiming frame{pts - 20'000'000, pts - kMs, 0};
                pacer.onFrameArrived(frame);
            }
            const auto time = std::llround((ns + offset(i)) / quantum) * quantum;
            if (pacer.trackVsync(10'000'000'000LL + time)) {
                assert(i <= change);
                ++switches;
                pivot = pacer.vsyncIndex() - i;
            }
        }
        assert(switches == 1 && pacer.vsyncIndex() == pivot + callback);
        const bool locked = pacer.phaseLocked();
        assert(callback < 540 || locked);
        const int64_t os = std::llround(1e9 / hz);
        assert(pacer.setVsyncPeriod(os, true) == (hz != 120.));
        assert(pacer.phaseLocked() == (locked && hz == 120.));
        assert(!pacer.setVsyncPeriod(os, true));
    };
    // At an early OS callback there may be just nine matching spans,
    // or a single ramp with no visible wrap yet.
    confirm(120., [](int i) { return i <= 0 ? 0 : ((i + 44) % 51 - 25) * 10'000; }, 0, 90, 1, 60);
    confirm(120., [](int i) { return i <= 0 ? 0 : (2 * (i % 60) - 59) * 250'000 / 59; }, 0, 90, 1, 55);
    // The short same-parity spans resolve a 1,111 ns step even though a
    // constant clock can absorb it inside the longer spans' error band.
    for (int change : {55, 64, 90}) {
        confirm(119.984, [](int i) { return i <= 0 ? 0 : (i % 2 ? 10'000 : -10'000); }, 0, change);
    }
    // A single late callback after the jitter ends must not truncate the
    // clean run. Jitter on the old clock can also shift the switch timestamp.
    for (double hz : {120., 119.984}) {
        for (const auto& spike : {std::tuple{75, 5'000, 250'000}, {79, 10'000, 50'000}}) {
            confirm(hz, [&](int i) {
                const auto [at, delay, amplitude] = spike;
                if (i == at) return delay;
                return i <= 0 || i > 60 ? 0 : (2 * (i % 20) - 19) * amplitude / 19;
            });
        }
        confirm(hz, [](int i) { return i <= 60 && i % 3 == 0 ? 100'000 : 0; });
        confirm(hz, [](int i) { return i > 60 ? 0 : (i % 40 >= 20 ? 50'000 : -50'000); }, 0, 90, 1'000);
    }
    // A square wave as small as the timestamp quantum can look like
    // a clean run if only its last sample is used to bound the slope.
    for (int until : {64, 540}) {
        confirm(119.984, [=](int i) {
            return i <= 0 || i > until ? 0 : (i % 60 >= 30 ? 10'000 : -10'000);
        }, 0, 55, 10'000);
    }
    for (double hz : {120., 119.88}) {
        // Forty matching spans precede a clean suffix. Rounding or a
        // displaced timestamp in that suffix must preserve the first clock.
        for (int quantum : {1, 1'000, 10'000}) {
            confirm(hz, [=](int i) {
                if (i == 79 && quantum == 1) return 1'000;
                return i <= 0 || i > 60 ? 0 : (2 * (i % 20) - 19) * 250'000 / 19;
            }, 0, 90, quantum);
        }
        // Ten 500 ms spans and five more crossing the switch. Jitter
        // stops at 75, leaving four clean timestamps at early confirmation.
        for (int callback : {79, 540}) {
            confirm(hz, [](int i) {
                return i <= 0 || i > 75 ? 0 : (2 * (i % 60) - 59) * 250'000 / 59;
            }, 0, 70, 1, callback);
        }
        // A constant offset cannot outweigh 67 identical 12-tick spans.
        confirm(hz, [](int i) { return i <= 0 ? 0 : (i % 12) * 20'000; });
        // Quantization applies to timestamps, not to the underlying period.
        confirm(hz, [](int i) { return i <= 0 ? 0 : (2 * (i % 59) - 58) * 250'000 / 58; }, 0, 90, 1'000);
        for (int delay : {1'000, 200'000}) {
            confirm(hz, [=](int i) {
                return i <= 0 ? 0 : (2 * (i % 60) - 59) * 250'000 / 59 + (i == 75 ? delay : 0);
            }, 0, 70);
        }
        // A short confirmation still has enough spans to recover the
        // original clock despite a burst and a switch in the same window.
        confirm(hz, [](int i) {
            return i <= 0 ? 0 : (2 * (i % 60) - 59) * 250'000 / 59 +
                (i >= 75 && i <= 77 ? 200'000 : 0);
        }, 0, 70, 1'000, 79);
        for (const auto& pattern : {
                 std::tuple{0, 50'000, 60}, {6, 20'000, 60}, {6, 250'000, 60},
                 {30, 20'000, 540}, {30, 120'000, 540}, {30, 120'000, 60},
                 {41, -120'000, 540}, {60, 250'000, 540}, {60, 250'000, 90}}) {
            std::minstd_rand noise(1);
            confirm(hz, [&](int i) {
                const auto [length, amplitude, until] = pattern;
                return i <= 0 || i > until ? 0 : length
                    ? (2 * (i % length) - length + 1) * amplitude / (length - 1)
                    : static_cast<int>(noise() % 100'001) - 50'000;
            });
        }
        // Excursions in either part of the fit return to the same phase.
        confirm(hz, [](int i) { return i == 12 ? 200'000 : 0; });
        confirm(hz, [](int i) { return i == 55 || i == 79 ? 200'000 : 0; });

        // A burst can displace the first, middle or last occurrence of a
        // phase. It must not turn a nearby partial cycle into a better fit.
        for (const auto& pattern : {std::tuple{60, 0, 75, 1, 1'000}, {60, 0, 75, 1, 200'000},
                                    {60, 40, 75, 3, 200'000}, {35, 29, 4, 3, 1'000},
                                    {35, 29, 39, 3, 1'000}}) {
            confirm(hz, [&](int i) {
                const auto [length, phase, start, ticks, delay] = pattern;
                if (i <= 0) return 0;
                const int ramp = (2 * ((i + phase) % length) - length + 1) * 250'000 / (length - 1);
                return ramp + (i >= start && i < start + ticks ? delay : 0);
            });
        }
        confirm(hz, [](int i) { return i <= 0 || i > 75 ? 0 : (2 * (i % 60) - 59) * 250'000 / 59; });

        // A missing wrap still leaves full cycles at other starting phases.
        for (int missed : {58, 60}) {
            for (int change : {55, 90}) {
                confirm(hz, [](int i) { return i <= 0 ? 0 : (2 * (i % 60) - 59) * 250'000 / 59; },
                        missed, change);
            }
        }
        // A long lag with five matching spans can look better centered
        // than the 54 complete spans of the 25-tick triangle.
        auto triangle = [](int length, int phase, int spike = 0) {
            return [=](int i) {
                if (i <= 0) return 0;
                const int x = 2 * ((i + phase) % length) - length;
                return (2 * std::abs(x) - length) * 250'000 / length + (i == spike ? 1'000 : 0);
            };
        };
        for (int missed : {0, 43}) confirm(hz, triangle(48, 5), missed);
        confirm(hz, triangle(48, 5, 12));
        for (int phase : {6, 7, 8}) confirm(hz, triangle(25, phase));
        for (int missed : {0, 75}) confirm(hz, triangle(15, 14), missed);
        // Jitter that crosses the switch can stop before the OS responds.
        for (int until : {60, 90}) {
            confirm(hz, [=](int i) { return i > until ? 0 : (2 * ((i + 240) % 60) - 59) * 120'000 / 59; });
        }
        confirm(hz, [](int i) { return i <= 0 ? 0 : (i % 28 >= 14 ? 250'000 : -250'000); }, 2);
    }
}

void testRefreshIndexAcrossPauses() {
    auto pause = [](double hz, int prior, int skipped, auto offset, bool exact,
                    int extraMiss = 0, int callback = 540) {
        FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
        int64_t before = 0;
        for (int i = -600; i <= 900; ++i) {
            if ((i > prior && i <= prior + skipped) || (extraMiss && i == extraMiss)) continue;
            const int64_t ns = std::llround(i * 1e9 / (i <= 0 ? 120. : hz));
            const int64_t previous = pacer.vsyncIndex();
            assert(!pacer.trackVsync(10'000'000'000LL + ns + offset(i + 600)));
            assert(pacer.vsyncIndex() >= previous);
            if (i == prior) before = pacer.vsyncIndex();
            if (exact && i == prior + skipped + 1) {
                assert(pacer.vsyncIndex() - before == skipped + 1);
            }
            if (i == prior + skipped + 65) assert(pacer.vsyncIndex() == i + 600);
            if (i == callback) assert(pacer.setVsyncPeriod(std::llround(1e9 / hz), true) == (hz != 120.));
        }
        assert(pacer.vsyncIndex() == 1500);
    };
    for (int prior = 1; prior <= 20; ++prior) {
        pause(118.5, prior, 60, [](int) { return 0; }, true);
    }
    // Three clean intervals still establish the new slope when an old
    // timestamp, far from the switch, is displaced by one microsecond.
    for (int callback : {64, 540}) {
        pause(118.5, 3, 60, [](int i) { return i == 570 ? 1'000 : 0; }, true, 0, callback);
    }
    // A single late timestamp at the boundary can also look like the
    // first interval of a new mode. Verify it against the resumed clock.
    pause(120., 0, 200, [](int i) { return i == 600 ? 100'000 : 0; }, false);
    for (int skipped : {10, 30, 60, 120, 200}) {
        for (int scale : {-50'000, 50'000}) {
            pause(120., -1, skipped, [=](int i) { return (2 * (i % 6) - 5) * scale; }, true);
            pause(118.5, 19, skipped, [=](int i) { return (2 * (i % 6) - 5) * scale; }, true);
        }
        for (double hz : {118.5, 121.5}) {
            pause(hz, 19, skipped, [](int) { return 0; }, true);
        }
    }
    // With few noisy samples the gap can be ambiguous. A settled run after
    // the pause must recover the index, including any provisional miss.
    for (int seed : {2, 18, 49}) {
        for (int extraMiss : {0, 211, 217, 269}) {
            for (int callback : {210, 220, 540}) {
                std::minstd_rand noise(seed);
                pause(118.08, 9, 200, [&](int) { return static_cast<int>(noise() % 500'001) - 250'000; },
                      false, extraMiss, callback);
            }
        }
    }

    // At 480 Hz the first resumed fit can straddle two slot counts.
    // The OS may respond on either side of that fit. At 120 Hz a second
    // gap can start while the first correction is still being applied.
    auto gaps = [](int from, int seed, int callback, int second = 0, int third = 0) {
        const double hz = from * .984;
        FramePacer pacer(PacingMode::Balanced, 60, std::llround(1e9 / from), JitterBuffer::Balanced);
        std::minstd_rand noise(seed);
        for (int i = -600; i <= 900; ++i) {
            if ((i >= 10 && i < 210) || (second && i >= second && i < second + 10) ||
                (third && i >= third && i < third + 70)) continue;
            const int jitter = static_cast<int>(noise() % 500'001) - 250'000;
            const int64_t ns = std::llround(i * 1e9 / (i <= 0 ? from : hz));
            const int64_t previous = pacer.vsyncIndex();
            assert(!pacer.trackVsync(30'000'000'000LL + ns + jitter));
            assert(pacer.vsyncIndex() >= previous);
            if (i == callback) assert(pacer.setVsyncPeriod(std::llround(1e9 / hz), true));
        }
        assert(pacer.vsyncIndex() == 1500);
        assert(!pacer.setVsyncPeriod(std::llround(1e9 / hz), true));
    };
    for (int callback : {210, 269, 270, 540}) gaps(480, 7, callback);
    for (int callback : {210, 540}) {
        for (int second : {211, 220}) gaps(120, 49, callback, second);
        for (int hz : {24, 120, 240, 480}) gaps(hz, 49, callback, 211, 222);
    }

    // A delayed resume or one disturbed interval cannot leave a 61-tick
    // pause open for a fractional change 30 ticks later to reinterpret.
    // Microsecond rounding also cancels over the 30 resumed refreshes.
    for (const auto& [gaps, at, delay, quantum] : {
             std::tuple{1, 0, 0, 1}, {10, 0, 0, 1}, {1, 1, 1'000, 1}, {10, 1, 1'000, 1},
             {10, 0, 100'000, 1}, {10, 29, 200'000, 1}, {1, 0, 0, 1'000}, {10, 0, 0, 1'000},
             {10, 0, 0, 10'000}}) {
        for (double hz : {120., 118.5}) {
            for (int callback : {1, 30, 510}) {
                FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
                const int boundary = gaps * 91;
                for (int i = -600; i <= boundary + 620; ++i) {
                    if (i > 0 && i < boundary && (i - 1) % 91 < 60) continue;
                    const double ns = std::min(i, boundary) * 1e9 / 120 + std::max(i - boundary, 0) * 1e9 / hz;
                    const int spike = i > 0 && i < boundary && i % 91 == 61 + at ? delay : 0;
                    assert(!pacer.trackVsync(30'000'000'000LL + std::llround(ns / quantum) * quantum + spike));
                    assert(pacer.vsyncIndex() == i + 600);
                    if (i == boundary + callback) {
                        assert(pacer.setVsyncPeriod(std::llround(1e9 / hz), true) == (hz != 120.));
                    }
                }
            }
        }
    }

    // A later mode notification must not recount a pause when the
    // resumed timestamps are displaced, alternating or coarsely rounded.
    auto resume = [](int from, int quantum, auto offset, int gap = 60, int wait = 30) {
        FramePacer pacer(PacingMode::Balanced, 60, std::llround(1e9 / from), JitterBuffer::Balanced);
        const double to = from * .9875;
        const int boundary = gap + wait;
        for (int i = -600; i <= boundary + 120; ++i) {
            if (i > 0 && i < gap) continue;
            const double ns = std::min(i, boundary) * 1e9 / from + std::max(i - boundary, 0) * 1e9 / to;
            const auto time = std::llround(ns / quantum) * quantum + (i >= gap ? offset(i - gap) : 0);
            assert(!pacer.trackVsync(30'000'000'000LL + time));
            if (i == boundary + 1) assert(pacer.setVsyncPeriod(std::llround(1e9 / to), true));
            assert(pacer.vsyncIndex() == i + 600);
        }
    };
    resume(120, 1, [](int i) { return i == 0 ? 2'000 : 0; });
    resume(120, 1'000, [](int i) { return i == 3 ? 10'000 : 0; });
    resume(120, 10'000, [](int i) { return i % 2 == 0 ? 50'000 : 0; });
    // The first three rounded intervals all measure 8.33 ms.
    resume(120, 10'000, [](int i) { return i == 0 ? 10'000 : 0; }, 61, 3);
    for (int from : {90, 144, 165}) {
        for (int quantum : {5'000, 10'000}) resume(from, quantum, [](int) { return 0; });
    }

    // The first ramp after a 300-tick pause at 240 Hz looks like drift
    // until it wraps. Keep the count on both sides of the first refit.
    for (int callback : {59, 60, 540}) {
        FramePacer pacer(PacingMode::Balanced, 60, 4'166'667, JitterBuffer::Balanced);
        for (int i = -900; i <= 620; ++i) {
            if (i > -300 && i < 0) continue;
            const int jitter = (2 * (std::max(i, 0) % 60) - 59) * 250'000 / 59;
            assert(!pacer.trackVsync(30'000'000'000LL + std::llround(i * 1e9 / 240) + jitter));
            assert(pacer.vsyncIndex() == i + 900);
            if (i == callback) assert(!pacer.setVsyncPeriod(4'166'667, true));
        }
    }

    // Every callback is a new pause. No short interval runs the resumed
    // clock fit, but the history and its pending gaps must stay bounded.
    FramePacer sparse(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
    for (int i = 0; i <= 10'000; ++i) {
        assert(!sparse.trackVsync(kStartNs + i * 100 * kMs));
        assert(sparse.vsyncIndex() == 12 * i);
        assert(sparse.pendingPausesForTest() <= pacer_detail::kVsyncWindow);
    }

    // Each gap projects to 79 ticks at 120 Hz, then the OS confirms 78 at
    // 118.5 Hz. The corrections outlive the window before a short interval
    // can reclaim even one slot. All 600 must still be applied on resume.
    FramePacer corrections(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
    int64_t time = kStartNs;
    assert(!corrections.trackVsync(time));
    for (int i = 1; i <= 600; ++i) {
        time += 78 * 8'438'819;
        assert(!corrections.trackVsync(time));
        assert(corrections.setVsyncPeriod(8'438'819, true));
        assert(corrections.setVsyncPeriod(8'333'333, true));
        assert(corrections.vsyncIndex() == 79 * i);
        assert(corrections.pendingPausesForTest() <= pacer_detail::kVsyncWindow);
    }
    for (int i = 1; i <= 620; ++i) {
        time += 8'333'333;
        assert(!corrections.trackVsync(time));
        assert(corrections.vsyncIndex() == 600 * 79 + std::max(0, i - 600));
    }
    assert(corrections.pendingPausesForTest() == 0);

    // A real miss advances the counter. A delayed run of the same duration
    // followed by a short catch-up interval must leave that count intact.
    for (int hz : {24, 120, 240, 480}) {
        for (int length = 1; length <= 20; ++length) {
            FramePacer pacer(PacingMode::Balanced, 60, std::llround(1e9 / hz), JitterBuffer::Balanced);
            for (int i = 0; i <= 1500; ++i) {
                if (i == 200) continue;
                const int delay = i >= 300 && i < 300 + length ? 960'000'000 / hz : 0;
                pacer.trackVsync(kStartNs + std::llround(i * 1e9 / hz) + delay);
                if (i == 201 || i == 300 + length || i == 1500) assert(pacer.vsyncIndex() == i);
            }
        }
    }
}

// Keep the evidence for the first switch independent of later jitter, gaps and refits.
// The OS either confirms that switch or reports a second, fractional one at tick 90.
void testDelayedRefreshConfirmation() {
    auto check = [](int from, int mid, double to, int callback, auto offset, int missed = 0, int skipAt = 75) {
        FramePacer pacer(PacingMode::Balanced, 60, std::llround(1e9 / from), JitterBuffer::Balanced);
        const int64_t os = std::llround(1e9 / to);
        int inferred = 0;
        int64_t pivot = 0;
        const int end = std::max(1500, callback + 60);
        for (int i = -240; i <= end; ++i) {
            if (i >= skipAt && i < skipAt + missed) continue;
            const double ns = i <= 0 ? i * 1e9 / from
                : std::min(i, 90) * 1e9 / mid + std::max(0, i - 90) * 1e9 / to;
            if (pacer.trackVsync(10'000'000'000LL + std::llround(ns) + (i > 0 ? offset(i) : 0))) {
                assert(i <= 90);
                ++inferred;
                pivot = pacer.vsyncIndex() - i;
            }
            if (i == callback) {
                assert(inferred == 1);
                assert(pacer.vsyncIndex() - i == pivot);
                assert(pacer.setVsyncPeriod(os, true) == (to != mid));
            }
        }
        assert(pacer.vsyncIndex() - end == pivot);
        assert(pacer.modePeriodNs() == os);
        assert(!pacer.setVsyncPeriod(os, true));
    };

    for (double to : {240., 239.76}) {
        for (int cb : {100, 540}) {
            for (int length = 1; length <= 6; ++length) {
                check(60, 240, to, cb, [=](int i) { return i >= 75 && i < 75 + length ? 4'000'000 : 0; });
            }
        }
    }
    for (int cb : {900, 5000}) {
        check(60, 120, 120., cb, [](int i) { return i > 500 ? 0 : (i % 120 >= 60 ? 250'000 : -250'000); });
        check(60, 120, 119.88, cb, [](int i) { return i > 45 ? 0 : (i % 25 >= 12 ? 250'000 : -250'000); });
    }
    check(60, 120, 119.88, 120, [](int i) { return i >= 80 ? 250'000 : 0; }, 5);
    check(60, 120, 120., 240, [](int i) { return i >= 135 ? 4'000'000 : 0; }, 60);
    check(60, 240, 239.76, 100, [](int i) { return std::llround(10'000 * std::cos(i * 3.141592653589793 / 45)); });
    check(120, 480, 479.52, 100, [](int i) { return std::llround(10'000 * std::cos(i * 3.141592653589793 / 60)); });
    check(60, 120, 119.88, 540, [](int i) { return i % 40 >= 20 ? 400'000 : -400'000; });
    check(60, 120, 119.976, 540, [](int) { return 0; });
    // Losing an observation before or inside the settled segment changes
    // the sample count, but not the slope against the true refresh indices.
    for (int mid : {24, 60, 144, 240, 480}) {
        for (double to : {static_cast<double>(mid), mid * .999}) {
            for (int skip : {0, 63, 75, 79}) {
                std::minstd_rand noise(10);
                check(120, mid, to, 540, [&](int i) {
                    return i > 60 ? 0 : static_cast<int>(noise() % 200'001) - 100'000;
                }, skip ? 1 : 0, skip);
            }
        }
    }
    // At 480 Hz opposite timestamp errors can exceed 20% of a refresh
    // even though the whole run stays inside a +/-250 us phase band.
    for (double to : {480., 479.52}) {
        for (int until : {60, 540}) {
            for (int seed : {3, 10, 90}) {
                std::minstd_rand noise(seed);
                check(120, 480, to, 540, [&](int i) {
                    return i > until ? 0 : static_cast<int>(noise() % 500'001) - 250'000;
                }, 1);
            }
        }
    }
    // At 240 Hz a single edge of the square wave plus noise can move a
    // shared endpoint by over 15% even when the pair spans two refreshes.
    for (double to : {240., 239.76}) {
        std::minstd_rand noise(1);
        check(60, 240, to, 540, [&](int i) {
            return (i % 25 >= 12 ? 250'000 : -250'000) + static_cast<int>(noise() % 200'001) - 100'000;
        });
    }
    check(60, 120, 120., 540, [](int i) { return i <= 45 ? ((i % 17) - 8) * 31'250 : 0; });
    check(60, 165, 165., 540, [](int i) {
        const double ns = i * 1e9 / 165;
        return std::llround(ns / 50'000) * 50'000 - std::llround(ns);
    });
    check(60, 120, 119.88, 100, [](int i) {
        return (i % 25 >= 12 ? 300'000 : -300'000) + (i == 75 ? 2'000'000 : 0);
    });
    for (int drift : {-500, 500}) {
        check(60, 144, 144., 120, [=](int i) { return i * drift; });
    }
    // At neighboring lags a smooth wave can still fit the noise band.
    // The full cycle separates crystal drift from a real period change.
    for (int drift : {-600, -500, 500, 600}) {
        FramePacer clock(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
        for (int i = -100; i <= 140; ++i) {
            const double phase = i <= 0 ? 0 : 250'000 * std::cos(i * 6.283185307179586 / 58) +
                i * drift + (i == 75 ? 200'000 : 0);
            const auto time = std::llround((i * 1e9 / (i <= 0 ? 60 : 120) + phase) / 1'000) * 1'000;
            clock.trackVsync(30'000'000'000LL + time);
        }
        assert(clock.setVsyncPeriod(8'333'333, true) == (std::abs(drift) > 500));
    }

    // A real fractional switch during a stutter clears the live fit before the short
    // catch-up interval arrives. The provisional extra slot must still be recoverable.
    FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
    for (int i = 0; i <= 120; ++i) {
        const double ns = std::min(i, 90) * 1e9 / 240 + std::max(0, i - 90) * 1e9 / 239.76;
        pacer.trackVsync(kStartNs + std::llround(ns) + (i >= 99 && i <= 102 ? 4'000'000 : 0));
        if (i == 100) assert(pacer.setVsyncPeriod(std::llround(1e9 / 239.76), true));
    }
    assert(pacer.vsyncIndex() == 120);

    // Extrapolating the tilt from one late timestamp across a long pause costs a slot.
    FramePacer paused(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
    for (int i = 0; i <= 300; ++i) {
        if (i >= 100 && i < 160) continue;
        const int jitter = (i % 120 >= 60 ? 250'000 : -250'000) + (i == 75 ? 3'750'000 : 0);
        paused.trackVsync(kStartNs + std::llround(i * 1e9 / 120) + jitter - (i >= 160 ? 3'000'000 : 0));
    }
    assert(paused.vsyncIndex() == 300);
}

}  // namespace

int main() {
    testPeriodicRefreshInference();
    testRefreshIndexAcrossPauses();
    testDelayedRefreshConfirmation();
    testWholeMultipleShowsAFrameEachTurn();
    testOtherRefreshesShowAFrameEachVsync();
    testLateFrameStartsTheTurnsAgain();
    testBurstSettlesBack();
    testFasterHostMovesTheTurnsEarlier();
    testMuchFasterHostSkipsNothing();
    testStalledFramesWaitNoLongerThanTwoVsyncs();
    testJitterSkipsNothing();
    testSlotHistoryMatchesSortedWindow();
    testScratchStopsGrowingAfterWarmUp();
    testPeriodFitFollowsTheVsyncsWithGatedRefits();
    testSteadyVsyncWindowKeepsTransitionHistory();
    testBalancedShowsNewestFrameOnBurstAndHighFps();
    testBalancedSkipsNothingAtMatchedRate();
    testSmoothnessRecoversFromBurstOnOneToOneAndNonMultiple();

    // Balanced at non-integer refresh ratios (60 fps on 90 Hz and 90 fps on 120 Hz) must
    // deliver full stream frame rate with 0 drops instead of locking to 45 / 60 fps.
    {
        std::vector<int64_t> stream60;
        for (int i = 0; i < 600; i++) {
            stream60.push_back(kStartNs - kMs + i * 16'666'666LL);
        }
        const Run on90 = run(PacingMode::Balanced, 60, 11'111'111, stream60, 905);
        assert(on90.waitedNs.size() == 600);
        assert(on90.skipped == 0);
        assert(on90.overflowed == 0);

        std::vector<int64_t> stream90;
        for (int i = 0; i < 900; i++) {
            stream90.push_back(kStartNs - kMs + i * 11'111'111LL);
        }
        const Run on120 = run(PacingMode::Balanced, 90, 8'333'333, stream90, 1205);
        assert(on120.waitedNs.size() == 900);
        assert(on120.skipped == 0);
        assert(on120.overflowed == 0);

        // Transient jitter / stalls on Balanced must drain back to steady-state queue latency
        // instead of permanently retaining an extra frame of latency and overflowing under later
        // jitter (60 fps on 144 Hz with +16 ms delay on frame 60 and -9 ms early frame 301, plus
        // multi-frame stalls across 60@144, 60@120, 60@90, and 90@120).
        const int64_t period144Ns = 1'000'000'000 / 144;
        for (int early301Ms : {0, 9}) {
            std::vector<int64_t> delayed;
            for (int i = 0; i < 600; i++) {
                delayed.push_back(kStartNs - kMs + static_cast<int64_t>(i) * 16'666'666LL);
            }
            delayed[60] += 16 * kMs;
            if (early301Ms > 0) {
                delayed[301] -= early301Ms * kMs;
            }
            const Run out = run(PacingMode::Balanced, 60, period144Ns, delayed, 1500);
            assert(out.waitedNs.size() == 600);
            assert(out.skipped == 0);
            assert(out.overflowed == 0);
            int64_t tailSum = 0;
            for (size_t i = out.waitedNs.size() - 60; i < out.waitedNs.size(); i++) {
                tailSum += out.waitedNs[i];
            }
            assert(tailSum / 60 < 5 * kMs);
        }

        struct StallCase {
            int fps;
            int64_t periodNs;
            int64_t frameNs;
        };
        for (const StallCase& sc : std::vector<StallCase>{
                 {60, period144Ns, 16'666'666LL},
                 {60, 8'333'333LL, 16'666'666LL},
                 {60, 11'111'111LL, 16'666'666LL},
                 {90, 8'333'333LL, 11'111'111LL},
             }) {
            for (int delayMs : {16, 40, 100}) {
                std::vector<int64_t> stalled;
                for (int i = 0; i < 600; i++) {
                    int64_t t = kStartNs - kMs + static_cast<int64_t>(i) * sc.frameNs;
                    if (i == 60) t += static_cast<int64_t>(delayMs) * kMs;
                    if (i > 0) t = std::max(t, stalled[static_cast<size_t>(i - 1)]);
                    stalled.push_back(t);
                }
                if (sc.frameNs > 12 * kMs) {
                    stalled[301] -= 9 * kMs;
                }
                const int vsyncs = static_cast<int>((stalled.back() - kStartNs) / sc.periodNs) + 30;
                const Run out = run(PacingMode::Balanced, sc.fps, sc.periodNs, stalled, vsyncs);
                assert(out.skipped == 0);
                if (delayMs * kMs < sc.frameNs) {
                    assert(out.waitedNs.size() == 600);
                    assert(out.overflowed == 0);
                }
                int64_t tailSum = 0;
                for (size_t i = out.waitedNs.size() - 60; i < out.waitedNs.size(); i++) {
                    tailSum += out.waitedNs[i];
                }
                assert(tailSum / 60 < sc.periodNs + 2'500'000LL);
            }
        }

        // Integer-multiple Balanced cadence (60 fps on 120 Hz) must stay steady under +/-1 ms
        // alternating and random jitter instead of alternating 1- and 3-refresh gaps.
        {
            const int64_t period120Ns = 8'333'333;
            std::vector<int64_t> alt;
            for (int i = 0; i < 600; i++) {
                alt.push_back(kStartNs + static_cast<int64_t>(i) * 16'666'666LL +
                              (i % 2 == 0 ? -kMs : kMs));
            }
            const Run altRun = run(PacingMode::Balanced, 60, period120Ns, alt, 1220);
            assert(altRun.waitedNs.size() == 600);
            assert(altRun.skipped == 0);
            assert(altRun.overflowed == 0);
            assert(altRun.count(1) == 0);
            assert(altRun.count(2) == 598);
            assert(altRun.count(3) == 1);

            Random rng{12345};
            std::vector<int64_t> rnd;
            for (int i = 0; i < 600; i++) {
                const int64_t off = rng.below(2 * kMs + 1) - kMs;
                rnd.push_back(kStartNs + static_cast<int64_t>(i) * 16'666'666LL + off);
            }
            const Run rndRun = run(PacingMode::Balanced, 60, period120Ns, rnd, 1220);
            assert(rndRun.waitedNs.size() == 600);
            assert(rndRun.skipped == 0);
            assert(rndRun.overflowed == 0);
            assert(rndRun.count(1) == 0);
            assert(rndRun.count(3) <= 1);

            // With a 2.75 ms initial queue wait on 60@120, an 8 ms or 16 ms single-frame delay
            // must drain back to ~2.75 ms (not stay permanently shifted at 11.083 ms) with 0 drops.
            for (int delayMs : {0, 8, 16}) {
                for (int earlyMs : {0, 9}) {
                    std::vector<int64_t> stalled;
                    for (int i = 0; i < 600; i++) {
                        stalled.push_back(kStartNs - 2'750'000LL +
                                          static_cast<int64_t>(i) * (2 * period120Ns) +
                                          (i == 60 ? delayMs * kMs : i == 301 ? -earlyMs * kMs : 0));
                    }
                    const Run out = run(PacingMode::Balanced, 60, period120Ns, stalled, 1220);
                    assert(out.waitedNs.size() == 600);
                    assert(out.skipped == 0);
                    assert(out.overflowed == 0);
                    int64_t tailSum = 0;
                    for (size_t i = out.waitedNs.size() - 60; i < out.waitedNs.size(); i++) {
                        tailSum += out.waitedNs[i];
                    }
                    assert(tailSum / 60 < 4 * kMs);
                }
            }

            // Periodic sub-threshold jitter (every 10th frame delayed 0.8 ms or 2.0 ms on
            // 2.75 ms headroom, still making the earlier refresh) must not reset hysteresis
            // and trap 60@120 one refresh behind after an 8 ms stall.
            for (int jitterUs : {0, 700, 800, 1500, 2000}) {
                std::vector<int64_t> periodic;
                for (int i = 0; i < 600; i++) {
                    const int64_t offsetNs =
                        (i == 60) ? 8 * kMs : (i % 10 == 9 ? static_cast<int64_t>(jitterUs) * 1'000LL : 0LL);
                    periodic.push_back(kStartNs - 2'750'000LL +
                                       static_cast<int64_t>(i) * (2 * period120Ns) + offsetNs);
                }
                const Run out = run(PacingMode::Balanced, 60, period120Ns, periodic, 1220);
                assert(out.waitedNs.size() == 600);
                assert(out.skipped == 0);
                assert(out.overflowed == 0);
                assert(out.count(1) == 1);
                assert(out.count(3) == 1);
                int64_t tailSum = 0;
                for (size_t i = out.waitedNs.size() - 60; i < out.waitedNs.size(); i++) {
                    tailSum += out.waitedNs[i];
                }
                assert(tailSum / 60 < 4 * kMs);
            }
        }

        // Fractional Balanced (90 fps on 144 Hz) must trim post-stall fractional grid lag back
        // to zero-backlog latency (~3.78 ms, not 9.33 ms) even when a double delay (frame 62
        // +16 ms, frame 63 +6 ms) shifts phase, preventing overflow when frame 301 arrives
        // 10.5 ms early.
        {
            const int64_t frame90Ns = 1'000'000'000 / 90;
            for (int early301Us : {0, 10'500}) {
                std::vector<int64_t> delayed;
                for (int i = 0; i < 600; i++) {
                    delayed.push_back(kStartNs - kMs + static_cast<int64_t>(i) * frame90Ns);
                }
                delayed[62] += 16 * kMs;
                delayed[63] += 6 * kMs;
                if (early301Us > 0) {
                    delayed[301] -= static_cast<int64_t>(early301Us) * 1'000LL;
                }
                const Run out = run(PacingMode::Balanced, 90, period144Ns, delayed, 1000);
                assert(out.waitedNs.size() == 600);
                assert(out.skipped == 0);
                assert(out.overflowed == 0);
                int64_t tailSum = 0;
                for (size_t i = out.waitedNs.size() - 60; i < out.waitedNs.size(); i++) {
                    tailSum += out.waitedNs[i];
                }
                assert(tailSum / 60 < 4'500'000LL);
            }
        }
    }

    // Live mid-stream FPS change (0x553C) from 60 to 120 fps on 120 Hz must immediately step
    // from every-other-vsync turns to every-vsync turns.
    {
        const int64_t period120Ns = 8'333'333;
        FramePacer pacer(PacingMode::Balanced, 60, period120Ns, JitterBuffer::Balanced);
        int shown60 = 0;
        for (int v = 0; v < 20; v++) {
            const int64_t vsyncNs = kStartNs + v * period120Ns;
            FrameTiming f {};
            f.arrivalNs = vsyncNs - kMs;
            if (pacer.onVsync(vsyncNs, &f, 1) >= 0) shown60++;
        }
        assert(shown60 == 10);
        pacer.setStreamFrameRateMilliHz(120'000);
        int shown120 = 0;
        for (int v = 20; v < 40; v++) {
            const int64_t vsyncNs = kStartNs + v * period120Ns;
            FrameTiming f {};
            f.arrivalNs = vsyncNs - kMs;
            if (pacer.onVsync(vsyncNs, &f, 1) >= 0) shown120++;
        }
        assert(shown120 == 20);
    }

    // Sustained 120 -> 144 Hz refresh transition (16.7% shift, previously inside trackVsyncPeriod's
    // 3/4..5/4 blind spot and rejected by trackVsync's 10% guard) must converge without a callback,
    // while a brief stutter burst must not trigger a false switch.
    {
        FramePacer pacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
        int64_t t = kStartNs;
        for (int v = 0; v < 80; v++) {
            t += 8'333'333;
            pacer.onVsync(t, nullptr, 0);
        }
        // Brief 4-vsync stutter burst must not falsely switch period.
        for (int v = 0; v < 4; v++) {
            t += 16'666'667;
            pacer.onVsync(t, nullptr, 0);
        }
        assert(std::llabs(pacer.vsyncPeriodNs() - 8'333'333) < 200'000);
        // Sustained switch to 144 Hz (6_944_444 ns).
        for (int v = 0; v < 80; v++) {
            t += 6'944'444;
            pacer.onVsync(t, nullptr, 0);
        }
        assert(std::llabs(pacer.vsyncPeriodNs() - 6'944'444) < 100'000);

        // Sustained alternating (+/-100 us at 120 Hz, +/-50 us at 240 Hz, +/-25 us at 480 Hz)
        // and 3-cycle asymmetric timestamp jitter must never trigger false >2% refresh-rate
        // transitions or break HostTimed lock / Smoothness 2-refresh spacing.
        for (int hz : {120, 240, 480}) {
            const int64_t jitter = 12'000'000 / hz;
            const int64_t period = std::llround(1e9 / hz);
            for (PacingMode mode : {PacingMode::HostTimed, PacingMode::Smoothness}) {
                FramePacer jitterPacer(mode, hz / 2, period, JitterBuffer::Balanced);
                std::vector<FrameTiming> q;
                int next = 0, last = -1, irregular = 0, locked = 0, jumps = 0;
                auto at = [hz](int v) { return kStartNs + std::llround(v * 1e9 / hz); };
                for (int v = 0; v < 6 * hz; v++) {
                    const int64_t vsyncNs = at(v) + ((v % 2) ? -jitter : jitter);
                    for (;;) {
                        const int64_t ideal = at(2 * next);
                        const int64_t ready = ideal + (mode == PacingMode::HostTimed
                                                           ? -1'000'000
                                                           : (next % 2 ? -500'000 : 500'000));
                        if (ready > vsyncNs) break;
                        FrameTiming frame {ideal - 20'000'000, ready, 0};
                        jitterPacer.onFrameArrived(frame);
                        q.push_back(frame);
                        next++;
                    }
                    const int64_t prevPeriod = jitterPacer.vsyncPeriodNs();
                    const int ch = jitterPacer.onVsync(vsyncNs, q.data(), q.size());
                    if (std::llabs(jitterPacer.vsyncPeriodNs() - prevPeriod) * 50 > prevPeriod) {
                        jumps++;
                    }
                    if (jitterPacer.phaseLocked()) locked++;
                    if (ch >= 0) {
                        if (last >= 0 && v - last != 2) irregular++;
                        last = v;
                        q.erase(q.begin(), q.begin() + ch + 1);
                    }
                }
                assert(jumps == 0);
                assert(irregular == 0);
                if (mode == PacingMode::HostTimed) {
                    assert(locked > 0);
                }
            }
        }
        // Asymmetric 3-cycle jitter (+200, +200, -400 us on 120 Hz) and 6-refresh sawtooth jitter
        // (-450, -270, -90, +90, +270, +450 us at 120 Hz, scaled for 240/480 Hz) must also stay
        // free of false >2% refresh-rate jumps.
        {
            FramePacer asymPacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
            int64_t ts = kStartNs;
            const int64_t offsets[3] = {200'000, 200'000, -400'000};
            for (int v = 0; v < 600; v++) {
                ts += 8'333'333 + offsets[v % 3];
                const int64_t prevPeriod = asymPacer.vsyncPeriodNs();
                asymPacer.onVsync(ts, nullptr, 0);
                assert(std::llabs(asymPacer.vsyncPeriodNs() - prevPeriod) * 50 <= prevPeriod);
            }
        }
        for (int hz : {120, 240, 480}) {
            const int64_t jitter = 10'800'000 / hz;
            const int64_t period = std::llround(1e9 / hz);
            FramePacer sawPacer(PacingMode::HostTimed, hz / 2, period, JitterBuffer::Balanced);
            std::vector<FrameTiming> q;
            int next = 0, last = -1, irregular = 0, locked = 0, jumps = 0;
            auto at = [hz](int v) { return kStartNs + std::llround(v * 1e9 / hz); };
            for (int v = 0; v < 6 * hz; v++) {
                const int64_t vsyncNs = at(v) + ((v % 6) * 2 - 5) * jitter;
                for (;;) {
                    const int64_t ideal = at(2 * next);
                    const int64_t ready = ideal - 1'000'000;
                    if (ready > vsyncNs) break;
                    FrameTiming frame {ideal - 20'000'000, ready, 0};
                    sawPacer.onFrameArrived(frame);
                    q.push_back(frame);
                    next++;
                }
                const int64_t prevPeriod = sawPacer.vsyncPeriodNs();
                const int ch = sawPacer.onVsync(vsyncNs, q.data(), q.size());
                if (std::llabs(sawPacer.vsyncPeriodNs() - prevPeriod) * 50 > prevPeriod) jumps++;
                if (sawPacer.phaseLocked()) locked++;
                if (ch >= 0) {
                    if (last >= 0 && v - last != 2) irregular++;
                    last = v;
                    q.erase(q.begin(), q.begin() + ch + 1);
                }
            }
            assert(jumps == 0);
            assert(irregular == 0);
            assert(locked > 0);
        }

        // Alternating jitter combined with one missed callback per second or occasional +/-4.5 ms
        // single-callback stutters must reject outlier windows instead of triggering false >2%
        // refresh-rate switches.
        for (int hz : {120, 240, 480}) {
            const int64_t period = std::llround(1e9 / hz);
            FramePacer missPacer(PacingMode::HostTimed, hz / 2, period, JitterBuffer::Balanced);
            std::vector<FrameTiming> q;
            int next = 0, locked = 0, jumps = 0;
            auto at = [hz](int v) { return kStartNs + std::llround(v * 1e9 / hz); };
            for (int v = 0; v < 6 * hz; v++) {
                if (v % hz == 59) continue;
                const int64_t vsyncNs = at(v) + ((v % 2) * 2 - 1) * (12'000'000 / hz);
                for (;;) {
                    const int64_t ideal = at(2 * next);
                    const int64_t ready = ideal - 1'000'000;
                    if (ready > vsyncNs) break;
                    FrameTiming frame {ideal - 20'000'000, ready, 0};
                    missPacer.onFrameArrived(frame);
                    q.push_back(frame);
                    next++;
                }
                const int64_t prevPeriod = missPacer.vsyncPeriodNs();
                const int ch = missPacer.onVsync(vsyncNs, q.data(), q.size());
                if (std::llabs(missPacer.vsyncPeriodNs() - prevPeriod) * 50 > prevPeriod) jumps++;
                if (missPacer.phaseLocked()) locked++;
                if (ch >= 0) {
                    q.erase(q.begin(), q.begin() + ch + 1);
                }
            }
            assert(jumps == 0);
            assert(locked > 0);
        }
        for (int64_t stutterNs : {4'500'000LL, -4'500'000LL, 8'000'000LL}) {
            for (int atCallback : {30, 70}) {
                FramePacer stutterPacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
                auto at = [](int v) { return kStartNs + std::llround(v * 1e9 / 120.0); };
                int jumps = 0;
                for (int v = 0; v < 720; v++) {
                    int64_t ts = at(v) + ((v % 2) * 2 - 1) * 100'000;
                    if (v == atCallback) {
                        ts += stutterNs;
                    }
                    const int64_t prevPeriod = stutterPacer.vsyncPeriodNs();
                    stutterPacer.onVsync(ts, nullptr, 0);
                    if (std::llabs(stutterPacer.vsyncPeriodNs() - prevPeriod) * 50 > prevPeriod) jumps++;
                }
                assert(jumps == 0);
                assert(std::llabs(stutterPacer.vsyncPeriodNs() - 8'333'333) < 20'000);
            }
        }
        // Genuine refresh transitions without OS callbacks (120 -> 60 Hz, 120 -> 24 Hz,
        // 120 -> 60 Hz +/-700 us, 120 -> 144 Hz +/-250 us, and 120 -> 117 Hz) must switch via the
        // corroborated mode detector (updating modePeriodNs()) even with jitter and recurring misses.
        for (int toHz : {60, 24}) {
            const int64_t targetPeriod = std::llround(1e9 / toHz);
            FramePacer switchPacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
            for (int i = -240; i <= 900; i++) {
                if (i > 0 && i % 24 == 0) continue;
                const int64_t ts = 5'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120.0 : static_cast<double>(toHz)));
                switchPacer.onVsync(ts, nullptr, 0);
            }
            assert(std::llabs(switchPacer.vsyncPeriodNs() - targetPeriod) <= 1000);
            assert(std::llabs(switchPacer.modePeriodNs() - targetPeriod) * 50 <= targetPeriod);
        }
        for (int warm : {16, 60, 240}) {
            for (int hz : {60, 117, 144}) {
                if ((hz == 117) != (warm == 60)) continue;
                const int64_t jitterNs = hz == 60 ? 700'000 : hz == 117 ? 0 : 250'000;
                for (int skip : {0, 24}) {
                    if (skip && hz == 117) continue;
                    const int64_t targetPeriod = std::llround(1e9 / hz);
                    FramePacer pacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
                    int modeSwitches = 0;
                    int64_t lastMode = pacer.modePeriodNs();
                    for (int i = -warm; i <= 901; i++) {
                        if (skip && i > 0 && i % skip == 0) continue;
                        const int64_t ts = 5'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120.0 : static_cast<double>(hz)))
                                + (i > 0 ? jitterNs * (2 * (i % 2) - 1) : 0);
                        pacer.onVsync(ts, nullptr, 0);
                        if (pacer.modePeriodNs() != lastMode) {
                            modeSwitches++;
                            lastMode = pacer.modePeriodNs();
                        }
                    }
                    assert(modeSwitches == 1);
                    assert(std::llabs(pacer.vsyncPeriodNs() - targetPeriod) <= 1000);
                }
            }
        }
    }

    // Fractional 60.060 fps stream on 120.120 Hz panel initialized with exact milliHz rate must
    // deliver all 10,000 frames with zero overflows or drops (integer 60 fps rounding overflowed).
    {
        const int64_t periodNs = 1'000'000'000'000LL / 120'120;
        const int64_t frameNs = 1'000'000'000'000LL / 60'060;
        FramePacer pacer(PacingMode::Balanced, 60, periodNs, JitterBuffer::Balanced);
        pacer.setStreamFrameRateMilliHz(60'060);
        std::deque<FrameTiming> queue;
        int shown = 0;
        int overflowed = 0;
        int skipped = 0;
        int nextFrame = 0;
        for (int v = 0; v < 20'005; v++) {
            const int64_t vsyncNs = kStartNs + static_cast<int64_t>(v) * periodNs;
            while (nextFrame < 10'000 && kStartNs - kMs + static_cast<int64_t>(nextFrame) * frameNs <= vsyncNs) {
                FrameTiming timing {};
                timing.arrivalNs = kStartNs - kMs + static_cast<int64_t>(nextFrame) * frameNs;
                pacer.onFrameArrived(timing);
                queue.push_back(timing);
                if (queue.size() > pacer.maxQueued()) {
                    queue.pop_front();
                    overflowed++;
                }
                nextFrame++;
            }
            const std::vector<FrameTiming> waiting(queue.begin(), queue.end());
            const int choice = pacer.onVsync(vsyncNs, waiting.data(), waiting.size());
            if (choice >= 0) {
                skipped += choice;
                queue.erase(queue.begin(), queue.begin() + choice + 1);
                shown++;
            }
        }
        assert(shown == 10'000);
        assert(skipped == 0);
        assert(overflowed == 0);
    }

    // Balanced at near-matched rates (59 fps bunched, isolated-pair, steady queue wait, and
    // 59.94 fps on 60 Hz across 20,000 refreshes) must show every available frame without
    // holding across beat refreshes, overflowing, or doubling queue latency.
    {
        const Run fps59 = run(PacingMode::Balanced, 59, k60FpsNs,
                              bunched(1, 1'000'000'000 / 59, 590), 604);
        assert(fps59.waitedNs.size() == 590);
        assert(fps59.skipped == 0);
        assert(fps59.overflowed == 0);

        // Steady 59 fps (-10 ms offset) must keep mean queue wait ~8.3 ms (not ~16.4 ms) and
        // isolated pair arrivals (frame i % 59 == 32 arriving 100 us after predecessor) must not overflow.
        const int64_t interval59 = 1'000'000'000 / 59;
        std::vector<int64_t> steady59;
        std::vector<int64_t> pair59;
        for (int i = 0; i < 590; i++) {
            const int64_t base = kStartNs - 10 * kMs + static_cast<int64_t>(i) * interval59;
            steady59.push_back(base);
            if (i > 0 && i % 59 == 32) {
                pair59.push_back(pair59.back() + 100'000);
            } else {
                pair59.push_back(base);
            }
        }
        const Run steadyRun = run(PacingMode::Balanced, 59, k60FpsNs, steady59, 604);
        assert(steadyRun.waitedNs.size() == 590);
        assert(steadyRun.skipped == 0);
        assert(steadyRun.overflowed == 0);
        int64_t totalWait = 0;
        for (int64_t w : steadyRun.waitedNs) totalWait += w;
        assert(totalWait / static_cast<int64_t>(steadyRun.waitedNs.size()) < 10 * kMs);

        const Run pairRun = run(PacingMode::Balanced, 59, k60FpsNs, pair59, 604);
        assert(pairRun.waitedNs.size() == 590);
        assert(pairRun.skipped == 0);
        assert(pairRun.overflowed == 0);

        // 1.2x and exact 1.25x boundary rates (50 fps on 60 Hz, 120 fps on 144 Hz, and 48 fps
        // on both truncated 16,666,666 ns and rounded 16,666,667 ns 60 Hz periods) must stay
        // drop-free with low queue latency.
        const Run fps50on60 = run(PacingMode::Balanced, 50, k60FpsNs,
                                  bunched(1, 20 * kMs, 500), 610);
        assert(fps50on60.waitedNs.size() == 500);
        assert(fps50on60.skipped == 0);
        assert(fps50on60.overflowed == 0);

        const int64_t k144HzNs = 1'000'000'000 / 144;
        const int64_t k120FpsNs = 1'000'000'000 / 120;
        const Run fps120on144 = run(PacingMode::Balanced, 120, k144HzNs,
                                    bunched(1, k120FpsNs, 600), 730);
        assert(fps120on144.waitedNs.size() == 600);
        assert(fps120on144.skipped == 0);
        assert(fps120on144.overflowed == 0);

        const int64_t interval48 = 1'000'000'000 / 48;
        std::vector<int64_t> steady48;
        std::vector<int64_t> pair48;
        for (int i = 0; i < 480; i++) {
            const int64_t base = kStartNs - 14 * kMs + static_cast<int64_t>(i) * interval48;
            steady48.push_back(base);
            if (i == 32) {
                pair48.push_back(pair48.back() + 100'000);
            } else {
                pair48.push_back(base);
            }
        }
        for (int64_t period60 : {int64_t{16'666'666}, int64_t{16'666'667}}) {
            const Run steady48Run = run(PacingMode::Balanced, 48, period60, steady48, 610);
            assert(steady48Run.waitedNs.size() == 480);
            assert(steady48Run.skipped == 0);
            assert(steady48Run.overflowed == 0);
            int64_t waitSum = 0;
            for (int64_t w : steady48Run.waitedNs) waitSum += w;
            assert(waitSum / static_cast<int64_t>(steady48Run.waitedNs.size()) < 10 * kMs);

            const Run pair48Run = run(PacingMode::Balanced, 48, period60, pair48, 610);
            assert(pair48Run.waitedNs.size() == 480);
            assert(pair48Run.skipped == 0);
            assert(pair48Run.overflowed == 0);
        }

        // Exact fractional 1.25x / 2.5x boundaries with variable Choreographer vsync timestamps
        // (+/-100 ns, +/-1 us, +/-25 us): must stay drop-free and low-latency with exact milliHz.
        struct FracBoundary {
            int fpsMilliHz;
            int hzMilliHz;
        };
        for (const FracBoundary& fb : std::vector<FracBoundary>{
                 {95'000, 119'880},
                 {131'000, 165'000},
                 {192'000, 240'000},
                 {47'952, 59'940},
                 {95'904, 119'880},
                 {59'940, 74'925},
                 {23'976, 59'940},
                 {48'000, 60'000},
                 {96'000, 120'000},
             }) {
            const int64_t periodNs = std::llround(1e12 / fb.hzMilliHz);
            const int64_t frameNs = std::llround(1e12 / fb.fpsMilliHz);
            for (int jitNs : {100, 1'000, 25'000}) {
                FramePacer pacer(PacingMode::Balanced, (fb.fpsMilliHz + 500) / 1000, periodNs,
                                 JitterBuffer::Balanced);
                pacer.setStreamFrameRateMilliHz(fb.fpsMilliHz);
                std::deque<FrameTiming> q;
                int shown = 0, skipped = 0, overflowed = 0;
                int nextFrame = 0;
                int64_t waitSum = 0;
                const int totalFrames = 1'200;
                const int totalVsyncs = (totalFrames * fb.hzMilliHz) / fb.fpsMilliHz + 10;
                for (int v = 0; v < totalVsyncs; v++) {
                    const int64_t off = (v % 2 == 0) ? -jitNs : jitNs;
                    const int64_t vsyncNs =
                        kStartNs + std::llround(static_cast<double>(v) * 1e12 / fb.hzMilliHz) + off;
                    while (nextFrame < totalFrames) {
                        const int64_t arrivalNs =
                            kStartNs - 2'750'000LL +
                            std::llround(static_cast<double>(nextFrame) * 1e12 / fb.fpsMilliHz);
                        if (arrivalNs > vsyncNs) break;
                        FrameTiming ft {};
                        ft.arrivalNs = arrivalNs;
                        pacer.onFrameArrived(ft);
                        q.push_back(ft);
                        if (q.size() > pacer.maxQueued()) {
                            q.pop_front();
                            overflowed++;
                        }
                        nextFrame++;
                    }
                    const std::vector<FrameTiming> waiting(q.begin(), q.end());
                    const int choice = pacer.onVsync(vsyncNs, waiting.data(), waiting.size());
                    if (choice >= 0) {
                        skipped += choice;
                        waitSum += vsyncNs - q[static_cast<size_t>(choice)].arrivalNs;
                        q.erase(q.begin(), q.begin() + choice + 1);
                        shown++;
                    }
                }
                assert(shown == totalFrames);
                assert(skipped == 0);
                assert(overflowed == 0);
                assert(waitSum / shown < frameNs);
            }
        }

        // 59.94 fps (59,940 mHz) on 60.00 Hz across 20,000 refreshes (both bunched and isolated-pair).
        const int64_t frame5994Ns = 1'000'000'000'000LL / 59'940;
        for (int variant = 0; variant < 2; variant++) {
            FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
            pacer.setStreamFrameRateMilliHz(59'940);
            std::vector<int64_t> arrivals;
            if (variant == 0) {
                arrivals = bunched(1, frame5994Ns, 19'960);
            } else {
                for (int i = 0; i < 19'960; i++) {
                    const int64_t base = kStartNs - 10 * kMs + static_cast<int64_t>(i) * frame5994Ns;
                    if (i > 0 && i % 1000 == 500) {
                        arrivals.push_back(arrivals.back() + 100'000);
                    } else {
                        arrivals.push_back(base);
                    }
                }
            }
            std::deque<FrameTiming> queue;
            size_t nextFrame = 0;
            int shown = 0;
            int skipped = 0;
            int overflowed = 0;
            for (int v = 0; v < 20'005; v++) {
                const int64_t vsyncNs = kStartNs + static_cast<int64_t>(v) * k60FpsNs;
                while (nextFrame < arrivals.size() && arrivals[nextFrame] <= vsyncNs) {
                    FrameTiming timing {};
                    timing.arrivalNs = arrivals[nextFrame++];
                    pacer.onFrameArrived(timing);
                    queue.push_back(timing);
                    if (queue.size() > pacer.maxQueued()) {
                        queue.pop_front();
                        overflowed++;
                    }
                }
                const std::vector<FrameTiming> waiting(queue.begin(), queue.end());
                const int choice = pacer.onVsync(vsyncNs, waiting.data(), waiting.size());
                if (choice >= 0) {
                    skipped += choice;
                    queue.erase(queue.begin(), queue.begin() + choice + 1);
                    shown++;
                }
            }
            assert(shown == 19'960);
            assert(skipped == 0);
            assert(overflowed == 0);
        }
    }

    // Live FPS increase in HostTimed Instant mode while an earlier frame is already committed
    // three refreshes ahead (refresh 140 committed at refresh 137): both plannedVsyncNs() and
    // subsequent onVsync() callbacks at refreshes 138 and 139 must hold the newer frame instead
    // of violating presentation order ahead of refresh 140.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t k30FpsNs = 33'333'333;
        FramePacer pacer(PacingMode::HostTimed, 30, kPeriod120Ns, JitterBuffer::Instant);
        pacer.setPresentAhead(true);
        // Warm up vsync tracking and 30 fps slot cadence through refresh 137.
        int64_t ptsNs = 100'000'000;
        for (int v = 0; v <= 137; v++) {
            const int64_t vNs = kStartNs + static_cast<int64_t>(v) * kPeriod120Ns;
            pacer.onVsync(vNs, nullptr, 0);
            if (v % 4 == 0) {
                FrameTiming prime {};
                prime.arrivalNs = vNs + 1'000'000;
                prime.hostPtsNs = ptsNs;
                ptsNs += k30FpsNs;
                pacer.onFrameArrived(prime);
            }
        }
        const int64_t vsync137 = kStartNs + 137 * kPeriod120Ns;
        const int64_t vsync138 = kStartNs + 138 * kPeriod120Ns;
        const int64_t vsync139 = kStartNs + 139 * kPeriod120Ns;
        const int64_t vsync140 = kStartNs + 140 * kPeriod120Ns;
        // Commit a delayed 30 fps frame ahead onto refresh 140 (3 refreshes ahead of 137).
        FrameTiming first {};
        first.arrivalNs = vsync137 + 1'000'000;
        first.hostPtsNs = ptsNs;
        pacer.onFrameArrived(first);
        first.targetNs = vsync140;
        const int64_t plannedFirst = pacer.plannedVsyncNs(first);
        assert(plannedFirst >= vsync140 - kPeriod120Ns / 2);
        pacer.onPresentedAhead(plannedFirst);
        // Live FPS increases from 30 -> 120 fps at refresh 137 before refresh 140 scans out.
        pacer.setStreamFrameRateMilliHz(120'000);
        FrameTiming next {};
        next.arrivalNs = vsync137 + 2'000'000;
        next.hostPtsNs = first.hostPtsNs + k30FpsNs / 4;
        pacer.onFrameArrived(next);
        next.targetNs = vsync138;
        // Planning refuses to target refresh 138 ahead of committed refresh 140.
        assert(pacer.plannedVsyncNs(next) == 0);
        // Direct onVsync fallback at refreshes 138 and 139 must ALSO keep waiting.
        assert(pacer.onVsync(vsync138, &next, 1) == -1);
        assert(pacer.onVsync(vsync139, &next, 1) == -1);
        // Once refresh 140 arrives, the frame can finally be committed ahead for refresh 141
        // (or shown on vsync 140+) without violating ordering.
        const int choice140 = pacer.onVsync(vsync140, &next, 1);
        const int64_t planned140 = pacer.plannedVsyncNs(next);
        assert(choice140 >= 0 || planned140 >= vsync140 - kPeriod120Ns / 2);
    }

    // Corroborated refresh-rate transitions with alternating jitter and 1..3 consecutive skipped
    // callbacks (120->144 Hz +-250 us skip=1..3/24, 90->96 Hz +-350 us skip=0..1/24, 120->24 Hz
    // +-700 us skip=0..1/24, and 120->117 Hz) must each trigger exactly one mode transition and
    // converge to the true display period.
    {
        struct Case { int fromHz; int toHz; int64_t jitterNs; int skip; };
        const Case cases[] = {
            {120, 144, 250'000, 1},
            {120, 144, 250'000, 2},
            {120, 144, 250'000, 3},
            {90, 96, 350'000, 0},
            {90, 96, 350'000, 1},
            {120, 24, 700'000, 0},
            {120, 24, 700'000, 1},
            {120, 117, 0, 0},
        };
        for (const Case& c : cases) {
            const int64_t fromPeriod = std::llround(1e9 / c.fromHz);
            const int64_t expected = std::llround(1e9 / c.toHz);
            FramePacer pacer(PacingMode::Smoothness, 60, fromPeriod, JitterBuffer::Balanced);
            pacer.setVsyncPeriod(fromPeriod, true);
            int64_t lastMode = pacer.modePeriodNs();
            int modeSwitches = 0;
            for (int i = -240; i <= 1800; i++) {
                if (i >= 24 && i % 24 < c.skip) continue;
                const int64_t now = kStartNs
                    + std::llround(static_cast<double>(i) * 1e9 / (i <= 0 ? c.fromHz : c.toHz))
                    + (i > 0 ? c.jitterNs * (2 * (i % 2) - 1) : 0);
                pacer.onVsync(now, nullptr, 0);
                if (pacer.modePeriodNs() != lastMode) {
                    modeSwitches++;
                    lastMode = pacer.modePeriodNs();
                }
            }
            assert(modeSwitches == 1);
            assert(std::llabs(pacer.vsyncPeriodNs() - expected) < 1'000);
        }
    }

    // Near-rate changes between 0.5% and 2.0% (such as 120 -> 119.1, 119.0, 118.0 Hz) must not
    // stall in a refinement dead zone; 60 fps Smoothness at 120 -> 118 Hz must drop out of
    // 2-refresh holding and keep mean queue latency under 5 ms.
    {
        for (double toHz : {119.88, 119.1, 119.0, 118.0, 117.0}) {
            const int64_t expected = std::llround(1e9 / toHz);
            for (int warm : {0, 240}) {
                FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
                for (int i = -warm; i <= 2400; i++) {
                    const int64_t now = kStartNs
                        + std::llround(static_cast<double>(i) * 1e9 / (i <= 0 ? 120.0 : toHz));
                    pacer.onVsync(now, nullptr, 0);
                }
                assert(std::llabs(pacer.vsyncPeriodNs() - expected) <= 500);
            }
        }
        FramePacer pacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
        std::deque<FrameTiming> q;
        int64_t delaySum = 0;
        int64_t shown = 0;
        int64_t dropped = 0;
        int64_t frame = 0;
        for (int i = -240; i <= 7200; i++) {
            const int64_t now = kStartNs
                + std::llround(static_cast<double>(i) * 1e9 / (i <= 0 ? 120.0 : 118.0));
            for (; kStartNs + std::llround(static_cast<double>(frame) * 1e9 / 60.0) - kMs <= now; frame++) {
                const int64_t t = kStartNs + std::llround(static_cast<double>(frame) * 1e9 / 60.0) - kMs;
                FrameTiming f {};
                f.arrivalNs = t;
                f.hostPtsNs = t;
                pacer.onFrameArrived(f);
                q.push_back(f);
                if (q.size() > pacer.maxQueued()) {
                    q.pop_front();
                    if (i > 1000) dropped++;
                }
            }
            const std::vector<FrameTiming> waiting(q.begin(), q.end());
            const int idx = pacer.onVsync(now, waiting.data(), waiting.size());
            if (idx >= 0) {
                if (i > 1000) {
                    delaySum += now - q[idx].arrivalNs;
                    shown++;
                    dropped += idx;
                }
                q.erase(q.begin(), q.begin() + idx + 1);
            }
        }
        assert(std::llabs(pacer.vsyncPeriodNs() - 8'474'576) <= 500);
        assert(dropped == 0);
        assert(shown > 2000);
        assert(delaySum / shown < 5 * kMs);
    }

    // Extreme boundary rates with jitter (24 Hz with (i%3-1)*400 us and 480 Hz with +-50 us),
    // slow square-wave jitter on 120->117 Hz (+-300 / +-400 us over 24-tick blocks), and 90->96 Hz
    // (zero jitter + delayed OS callback, continuous sine, and 23-tick transient sine) must each
    // infer exactly one transition with no dead zone and no premature mixed-window double reset.
    {
        auto runTransition = [](int fromHz, int toHz, auto jitterFn, int warm, bool osCallback) {
            const int64_t p1 = std::llround(1e9 / fromHz);
            const int64_t p2 = std::llround(1e9 / toHz);
            FramePacer pacer(PacingMode::Smoothness, 60, p1, JitterBuffer::Balanced);
            int gen = 0;
            for (int i = -warm; i <= 1800; i++) {
                const int64_t t = 10'000'000'000LL
                    + std::llround(static_cast<double>(i) * 1e9 / (i <= 0 ? fromHz : toHz))
                    + (i > 0 ? jitterFn(i) : 0);
                if (pacer.trackVsync(t)) gen++;
                if (osCallback && i == 240 && pacer.setVsyncPeriod(p2, true)) gen++;
            }
            assert(gen == 1);
            assert(std::llabs(pacer.vsyncPeriodNs() - p2) < 1'000);
            if (osCallback) {
                assert(pacer.modePeriodNs() == p2);
            }
        };
        runTransition(120, 24, [](int i) -> int64_t { return (i % 3 - 1) * 400'000; }, 240, true);
        runTransition(120, 480, [](int i) -> int64_t { return ((i % 2) * 2 - 1) * 50'000; }, 0, true);
        runTransition(120, 117, [](int i) -> int64_t { return (i % 24 >= 12) ? 300'000 : -300'000; }, 0, true);
        runTransition(120, 117, [](int i) -> int64_t { return (i % 24 >= 12) ? 400'000 : -400'000; }, 0, true);
        runTransition(120, 117, [](int i) -> int64_t { return (i % 24 >= 12) ? 400'000 : -400'000; }, 240, true);
        runTransition(120, 117, [](int i) -> int64_t { return (i % 24 >= 12) ? 425'000 : -425'000; }, 0, true);
        runTransition(120, 117, [](int i) -> int64_t { return (i % 24 >= 12) ? 425'000 : -425'000; }, 240, true);
        runTransition(120, 117, [](int i) -> int64_t { return (i % 24 >= 12) ? 500'000 : -500'000; }, 0, true);
        runTransition(90, 96, [](int) -> int64_t { return 0; }, 240, true);
        runTransition(90, 96, [](int i) -> int64_t { return ((i % 2) * 2 - 1) * 250'000; }, 240, true);
        runTransition(90, 96, [](int i) -> int64_t { return i == 1 ? 100'000 : 0; }, 240, true);
        runTransition(90, 96, [](int) -> int64_t { return 40'000; }, 240, true);
        runTransition(90, 96, [](int i) -> int64_t { return std::llround(-1'000'000.0 * std::sin(i * 3.14159265358979323846 / 12.0)); }, 240, true);
        runTransition(90, 96, [](int i) -> int64_t { return i < 24 ? std::llround(-1'000'000.0 * std::sin(i * 3.14159265358979323846 / 12.0)) : 0; }, 240, true);
    }

    // A delayed OS callback for the inferred 117 Hz mode preserves the learned phase.
    // Probe both sides of the first full confirmation fit, and after the rolling fit fills.
    for (int amplitude : {300'000, 400'000, 425'000, 500'000}) {
        for (int warm : {0, 240}) {
            for (int at : {90, 120, 125, 130, 135, 140, 145, 150, 160, 165, 170, 180, 200,
                           215, 220, 230, 240, 260, 300, 310, 360, 480, 540, 600, 900}) {
                FramePacer pacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
                int transitions = 0;
                for (int i = -warm; i <= at; i++) {
                    const int jitter = i <= 0 ? 0 : (i % 24 >= 12 ? amplitude : -amplitude);
                    const int64_t t = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120 : 117)) + jitter;
                    if (pacer.trackVsync(t)) transitions++;
                }
                assert(transitions == 1);
                const int64_t confirmed = std::llround(1e9 / 117);
                assert(!pacer.setVsyncPeriod(confirmed, true));
                assert(pacer.modePeriodNs() == confirmed);
                assert(!pacer.setVsyncPeriod(confirmed, true));
            }
        }
    }

    // At 120 -> 117 Hz a few old intervals are close enough to pass as jitter.
    // Slow jitter (including strides that do not divide 120, such as 50) can also tilt a
    // fixed-size regression. Cover confirmation before and after the fit, then a real fractional change.
    for (int stride : {4, 8, 12, 20, 25, 30, 40, 50, 60}) {
        for (int amplitude : {100'000, 250'000, 425'000, 500'000}) {
            for (int at : {90, 305, 540}) {
                FramePacer pacer(PacingMode::Smoothness, 60, 8'333'333, JitterBuffer::Balanced);
                int transitions = 0;
                for (int i = -240; i <= at; i++) {
                    const int jitter = i <= 0 ? 0 : (i % stride >= stride / 2 ? amplitude : -amplitude);
                    const int64_t t = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120 : 117)) + jitter;
                    if (pacer.trackVsync(t)) transitions++;
                }
                assert(transitions == 1);
                assert(!pacer.setVsyncPeriod(std::llround(1e9 / 117), true));
                assert(pacer.setVsyncPeriod(std::llround(1e9 / 116.883), true));
            }
        }
    }

    // Alternating timestamp jitter cancels in even halves. It must not hide a distinct
    // fractional callback, whether it arrives while the post-inference fit is warming up
    // or long after a second fractional switch (60 -> 120 -> 119.88 Hz) has filled vsyncs_.
    for (int amplitude : {50'000, 75'000, 100'000, 150'000, 200'000, 250'000}) {
        for (int at : {70, 100, 115}) {
            FramePacer pacer(PacingMode::Smoothness, 60, k60FpsNs, JitterBuffer::Balanced);
            int transitions = 0;
            for (int i = -240; i <= at; i++) {
                const int jitter = i <= 0 ? 0 : (i % 2 ? amplitude : -amplitude);
                const int64_t t = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 60 : 120)) + jitter;
                if (pacer.trackVsync(t)) transitions++;
            }
            assert(transitions == 1);
            const int64_t fractional = std::llround(1e9 / 119.88);
            assert(pacer.setVsyncPeriod(fractional, true));
            assert(!pacer.setVsyncPeriod(fractional, true));
        }
    }
    for (int sign : {1, -1}) {
        for (int amplitude : {75'000, 250'000}) {
            for (int end : {100, 240, 540}) {
                for (int skipTick : {0, 24}) {
                    FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
                    int transitions = 0;
                    for (int i = -240; i <= end; i++) {
                        if (skipTick != 0 && i == skipTick) continue;
                        const int jitter = i <= 0 ? 0 : sign * (i % 2 ? amplitude : -amplitude);
                        const double base = i <= 0
                            ? static_cast<double>(i) * 1e9 / 60.0
                            : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / 119.88;
                        const int64_t t = 10'000'000'000LL + std::llround(base) + jitter;
                        if (pacer.trackVsync(t)) transitions++;
                    }
                    assert(transitions == 1);
                    const int64_t fractional = std::llround(1e9 / 119.88);
                    assert(pacer.setVsyncPeriod(fractional, true));
                    assert(!pacer.setVsyncPeriod(fractional, true));
                }
            }
        }
    }
    // Slow periodic jitter (25-tick square wave) on 60 -> 120 -> 119.88 Hz must trigger a
    // genuine reset across both early (before the live tail fills) and late OS callbacks, while
    // single 120 -> 117 Hz switches under constant crystal offsets (0..51 ns), transient jitter
    // that later settles to clean timestamps, and smooth 120-tick cosine jitter must confirm
    // without a second reset.
    for (int end : {100, 168, 169, 240, 540}) {
        for (int until : {90, 540}) {
            for (int amp : {250'000, 400'000}) {
                if (amp > 250'000 && (end != 540 || until != 540)) continue;
                FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
                int transitions = 0;
                for (int i = -240; i <= end; i++) {
                    const int jitter = (i <= 0 || i > until) ? 0 : (i % 25 >= 12 ? amp : -amp);
                    const double base = i <= 0
                        ? static_cast<double>(i) * 1e9 / 60.0
                        : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / 119.88;
                    const int64_t t = 10'000'000'000LL + std::llround(base) + jitter;
                    if (pacer.trackVsync(t)) transitions++;
                }
                assert(transitions == 1);
                assert(pacer.setVsyncPeriod(std::llround(1e9 / 119.88), true));
                assert(!pacer.setVsyncPeriod(std::llround(1e9 / 119.88), true));
            }
        }
    }
    for (int delta : {0, 40, 51, 347}) {
        for (int amp : {0, 250'000}) {
            FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
            int transitions = 0;
            for (int i = -240; i <= 900; i++) {
                const int64_t ns = i <= 0 ? std::llround(i * 1e9 / 120.0) : i * (8'547'009LL + delta);
                const int jitter = (i <= 0 || amp == 0) ? 0 : (i % 60 >= 30 ? amp : -amp);
                if (pacer.trackVsync(10'000'000'000LL + ns + jitter)) transitions++;
            }
            assert(transitions == 1);
            assert(!pacer.setVsyncPeriod(8'547'009, true));
        }
    }
    for (int until : {90, 120, 540}) {
        FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
        int transitions = 0;
        for (int i = -240; i <= 540; i++) {
            const int jitter = (i <= 0 || i > until) ? 0 : (i % 25 >= 12 ? 250'000 : -250'000);
            const int64_t t = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120.0 : 117.0)) + jitter;
            if (pacer.trackVsync(t)) transitions++;
        }
        assert(transitions == 1);
        assert(!pacer.setVsyncPeriod(8'547'009, true));
    }
    for (int phase : {0, 30, 60, 90}) {
        for (int at : {90, 120, 150, 240, 540}) {
            FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
            int transitions = 0;
            for (int i = -240; i <= at; i++) {
                const int jitter = i <= 0 ? 0
                    : std::llround(250'000.0 * std::cos((i + phase) * 3.14159265358979323846 / 60.0));
                const int64_t t = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120.0 : 117.0)) + jitter;
                if (pacer.trackVsync(t)) transitions++;
            }
            assert(transitions == 1);
            assert(!pacer.setVsyncPeriod(std::llround(1e9 / 117.0), true));
        }
    }

    // A subsequent >2% OS refresh-rate change (e.g. 60 -> 120 -> 90/144 Hz before the first
    // switch was confirmed) must always reset pacing and converge to the new mode, and an isolated
    // callback timestamp spike must neither mask a genuine fractional switch nor cause a false reset.
    for (double hz : {120.0, 90.0, 144.0}) {
        FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
        auto ts = [&](int i) -> int64_t {
            const double ns = i <= 0
                ? static_cast<double>(i) * 1e9 / 60.0
                : std::min(i, 180) * 1e9 / 120.0 + std::max(i - 180, 0) * 1e9 / hz;
            return 10'000'000'000LL + std::llround(ns);
        };
        int transitions = 0;
        for (int i = -240; i <= 190; i++) {
            if (pacer.trackVsync(ts(i))) transitions++;
        }
        assert(transitions == 1);
        const int64_t os = std::llround(1e9 / hz);
        assert(pacer.setVsyncPeriod(os, true) == (hz != 120.0));
        assert(!pacer.setVsyncPeriod(os, true));
        int extra = 0;
        for (int i = 191; i <= 1200; i++) {
            if (pacer.trackVsync(ts(i))) extra++;
        }
        assert(extra == 0);
        assert(pacer.modePeriodNs() == os);
        assert(std::llabs(pacer.vsyncPeriodNs() - os) <= 500);
    }
    for (int spike : {0, 80'000, 250'000, 4'000'000}) {
        for (auto [hz, cbAt] : std::array<std::pair<double, int>, 3>{{{120.0, 100}, {119.88, 100}, {119.88, 540}}}) {
            for (int mode = 0; mode < 3; mode++) {
                if (spike == 0 && mode > 0) continue;
                FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
                int transitions = 0;
                for (int i = -240; i <= cbAt; i++) {
                    const double ns = i <= 0
                        ? static_cast<double>(i) * 1e9 / 60.0
                        : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / hz;
                    const bool spiked = (mode == 0 && i == 75) ||
                                        (mode == 1 && (i == 75 || i == 76)) ||
                                        (mode == 2 && i == cbAt - 1);
                    const int64_t t = 10'000'000'000LL + std::llround(ns) + (spiked ? spike : 0);
                    if (pacer.trackVsync(t)) transitions++;
                }
                assert(transitions == 1);
                const int64_t os = std::llround(1e9 / hz);
                assert(pacer.setVsyncPeriod(os, true) == (hz != 120.0));
                assert(!pacer.setVsyncPeriod(os, true));
            }
        }
    }
    // Sub-2% switch under slow stride-60 jitter on a short window and wide-spectrum NTSC
    // pull-down switches (24 -> 23.976 Hz and 480 -> 479.52 Hz) must reset cleanly.
    {
        FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
        int transitions = 0;
        for (int i = -240; i <= 100; i++) {
            const double ns = i <= 0
                ? static_cast<double>(i) * 1e9 / 60.0
                : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / 118.5;
            const int jitter = i <= 0 ? 0 : (((i / 60) % 2 == 0) ? 250'000 : -250'000);
            if (pacer.trackVsync(10'000'000'000LL + std::llround(ns) + jitter)) transitions++;
        }
        assert(transitions == 1);
        const int64_t os = std::llround(1e9 / 118.5);
        assert(pacer.setVsyncPeriod(os, true));
        assert(!pacer.setVsyncPeriod(os, true));
    }
    for (auto [fromHz, midHz, toHz] : std::array<std::tuple<double, double, double>, 4>{{
             {60.0, 24.0, 23.976},
             {60.0, 24.0, 24.0},
             {120.0, 480.0, 479.52},
             {120.0, 480.0, 480.0},
         }}) {
        FramePacer pacer(PacingMode::Balanced, 60, std::llround(1e9 / fromHz), JitterBuffer::Balanced);
        int transitions = 0;
        for (int i = -240; i <= 540; i++) {
            const double ns = i <= 0
                ? static_cast<double>(i) * 1e9 / fromHz
                : std::min(i, 90) * 1e9 / midHz + std::max(i - 90, 0) * 1e9 / toHz;
            if (pacer.trackVsync(10'000'000'000LL + std::llround(ns))) transitions++;
        }
        assert(transitions == 1);
        const int64_t os = std::llround(1e9 / toHz);
        assert(pacer.setVsyncPeriod(os, true) == (toHz != midHz));
        assert(!pacer.setVsyncPeriod(os, true));
    }

    // Combined square-wave jitter + isolated 4 ms spike, multi-tick stutters at 144 Hz (which
    // must not permanently slip vsyncIndex_), small 10 us cosine jitter on a single 120 -> 117 Hz
    // switch, very late confirmation (cb=900) after transient jitter, and brief phase-locked
    // multi-callback skips (ticks 75..79) must all confirm/reset accurately.
    for (int spike : {0, 4'000'000}) {
        for (auto [toHz, stride, half] : std::array<std::tuple<double, int, int>, 2>{{
                 {119.88, 25, 12},
                 {118.5, 60, 30},
             }}) {
            FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
            int transitions = 0;
            for (int i = -240; i <= 100; i++) {
                const double ns = i <= 0
                    ? static_cast<double>(i) * 1e9 / 60.0
                    : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / toHz;
                const int jitter = i <= 0 ? 0
                    : ((i % stride >= half ? 250'000 : -250'000) + (i == 75 ? spike : 0));
                if (pacer.trackVsync(10'000'000'000LL + std::llround(ns) + jitter)) transitions++;
            }
            assert(transitions == 1);
            const int64_t os = std::llround(1e9 / toHz);
            assert(pacer.setVsyncPeriod(os, true));
            assert(!pacer.setVsyncPeriod(os, true));
        }
    }
    for (int nSpikes : {0, 1, 2}) {
        for (int cbAt : {100, 540}) {
            FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
            int transitions = 0;
            int64_t pivot = 0;
            for (int i = -240; i <= cbAt; i++) {
                const double ns = i <= 0
                    ? static_cast<double>(i) * 1e9 / 60.0
                    : std::min(i, 90) * 1e9 / 144.0 + std::max(i - 90, 0) * 1e9 / 143.856;
                const int jitter = (i >= 75 && i < 75 + nSpikes) ? 4'000'000 : 0;
                if (pacer.trackVsync(10'000'000'000LL + std::llround(ns) + jitter)) {
                    transitions++;
                    pivot = pacer.vsyncIndex() - i;
                }
            }
            assert(transitions == 1);
            assert(pacer.vsyncIndex() - cbAt == pivot);
            const int64_t os = std::llround(1e9 / 143.856);
            assert(pacer.setVsyncPeriod(os, true));
            assert(!pacer.setVsyncPeriod(os, true));
        }
    }
    for (int amp : {0, 10'000, 250'000}) {
        for (int cbAt : {90, 150}) {
            FramePacer pacer(PacingMode::Balanced, 60, 8'333'333, JitterBuffer::Balanced);
            int transitions = 0;
            for (int i = -240; i <= cbAt; i++) {
                const int jitter = i <= 0 ? 0
                    : std::llround(amp * std::cos(i * 3.14159265358979323846 / 60.0));
                const int64_t t = 10'000'000'000LL + std::llround(i * 1e9 / (i <= 0 ? 120.0 : 117.0)) + jitter;
                if (pacer.trackVsync(t)) transitions++;
            }
            assert(transitions == 1);
            assert(!pacer.setVsyncPeriod(std::llround(1e9 / 117.0), true));
        }
    }
    for (int cbAt : {540, 900}) {
        FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
        int transitions = 0;
        for (int i = -240; i <= cbAt; i++) {
            const double ns = i <= 0
                ? static_cast<double>(i) * 1e9 / 60.0
                : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / 119.88;
            const int jitter = (i <= 0 || i > 90) ? 0 : (i % 25 >= 12 ? 250'000 : -250'000);
            if (pacer.trackVsync(10'000'000'000LL + std::llround(ns) + jitter)) transitions++;
        }
        assert(transitions == 1);
        const int64_t os = std::llround(1e9 / 119.88);
        assert(pacer.setVsyncPeriod(os, true));
        assert(!pacer.setVsyncPeriod(os, true));
    }
    for (int skipCount : {0, 5}) {
        FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
        int transitions = 0;
        for (int i = -240; i <= 120; i++) {
            if (i >= 75 && i < 75 + skipCount) continue;
            const double ns = i <= 0
                ? static_cast<double>(i) * 1e9 / 60.0
                : std::min(i, 90) * 1e9 / 120.0 + std::max(i - 90, 0) * 1e9 / 119.88;
            const int jitter = i <= 0 ? 0 : (i % 25 >= 12 ? 250'000 : -250'000);
            if (pacer.trackVsync(10'000'000'000LL + std::llround(ns) + jitter)) transitions++;
        }
        assert(transitions == 1);
        const int64_t os = std::llround(1e9 / 119.88);
        assert(pacer.setVsyncPeriod(os, true));
        assert(!pacer.setVsyncPeriod(os, true));
    }
    // An authoritative OS refresh callback immediately followed by another refresh switch
    // (before vsyncs_ outnumbers recentVsyncDeltas_) must not underflow history indexing.
    {
        FramePacer pacer(PacingMode::Balanced, 60, k60FpsNs, JitterBuffer::Balanced);
        for (int i = 0; i <= 10; i++) {
            pacer.trackVsync(10'000'000'000LL + std::llround(i * 1e9 / 60.0));
        }
        assert(pacer.setVsyncPeriod(std::llround(1e9 / 120.0), true));
        int transitions = 0;
        const int64_t pivot = 10'000'000'000LL + std::llround(10 * 1e9 / 60.0);
        for (int i = 1; i <= 100; i++) {
            if (pacer.trackVsync(pivot + std::llround(i * 1e9 / 90.0))) transitions++;
        }
        assert(transitions == 1);
        assert(!pacer.setVsyncPeriod(std::llround(1e9 / 90.0), true));
    }

    return 0;
}
