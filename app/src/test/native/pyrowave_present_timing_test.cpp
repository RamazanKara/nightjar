#include "../../main/jni/pyrowave-renderer/present_timing.h"

#include <algorithm>
#include <cassert>
#include <cstdint>
#include <limits>
#include <tuple>
#include <vector>

using Timing = PyroWavePresentTiming;
static constexpr int64_t ms = 1'000'000;
static constexpr int64_t epoch = 1'000 * ms;

static void testHostCadenceAndIdempotence() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.observeVsync(epoch);
    auto first = timing.plan(1'000'000, epoch + ms);
    assert(first.paced && first.targetNs == epoch + 10 * ms);
    assert(first.submitNs == epoch + 8 * ms);
    assert(first.desiredPresentNs == epoch + 5 * ms);

    // Two source frames arrive in a burst. Their display cadence still follows
    // the host clock, whose epoch is deliberately unrelated to the local clock.
    auto second = timing.plan(1'020'000, epoch + 2 * ms);
    assert(second.targetNs - first.targetNs == 20 * ms);
    auto repeated = timing.plan(1'020'000, epoch + 50 * ms);
    assert(repeated.targetNs == second.targetNs && repeated.submitNs == second.submitNs);
    auto third = timing.plan(1'040'000, epoch + 19 * ms);
    assert(third.targetNs - second.targetNs == 20 * ms);
}

static void testModesAndMissingHostClock() {
    for (auto mode : {Timing::Mode::Immediate, Timing::Mode::Balanced,
                      Timing::Mode::CapFps, Timing::Mode::Smoothness}) {
        Timing timing;
        timing.configure(mode, 10 * ms);
        timing.observeVsync(epoch);
        auto planned = timing.plan(1'000'000, epoch + ms);
        if (mode == Timing::Mode::Immediate) {
            assert(!planned.paced && planned.submitNs == epoch + ms);
            assert(planned.desiredPresentNs == 0);
        } else {
            const int cushion = mode == Timing::Mode::Balanced ? 1 : 2;
            assert(planned.targetNs == epoch + cushion * 10 * ms);
        }
        const auto absent = timing.plan(0, epoch + 2 * ms);
        assert(!absent.paced && absent.submitNs == epoch + 2 * ms);
        assert(absent.desiredPresentNs == 0);
    }
}

// Smoothest video and Balanced with FPS limit keep a stream frame of jitter in hand, not a refresh:
// at 50 fps on a 100 Hz screen a frame 18 ms late still makes the refresh its host time gives, two
// after the frame before. With a refresh's cushion that frame was up for three refreshes and the
// late one for one. Balanced keeps none.
static void testSmoothModesKeepAStreamFrameOfJitter() {
    for (auto mode : {Timing::Mode::CapFps, Timing::Mode::Smoothness}) {
        Timing timing;
        timing.configure(mode, 10 * ms);
        timing.setStreamInterval(20 * ms);
        timing.observeVsync(epoch);
        const auto first = timing.plan(1'000'000, epoch + ms);
        assert(first.targetNs == epoch + 30 * ms);
        const auto late = timing.plan(1'020'000, epoch + 21 * ms + 18 * ms);
        assert(late.targetNs - first.targetNs == 20 * ms);

        // 25 fps on 100 Hz: a frame 15 ms early keeps the host's cadence instead of starting the
        // timeline again, as its wait is under four cushions.
        Timing slow;
        slow.configure(mode, 10 * ms);
        slow.setStreamInterval(40 * ms);
        slow.observeVsync(epoch);
        const auto start = slow.plan(1'000'000, epoch + ms);
        assert(start.targetNs == epoch + 50 * ms);
        const auto early = slow.plan(1'040'000, epoch + 41 * ms - 15 * ms);
        assert(early.targetNs - start.targetNs == 40 * ms);
    }
    Timing balanced;
    balanced.configure(Timing::Mode::Balanced, 10 * ms);
    balanced.setStreamInterval(20 * ms);
    balanced.observeVsync(epoch);
    assert(balanced.plan(1'000'000, epoch + ms).targetNs == epoch + 10 * ms);

    // At a refresh that is no whole multiple of the stream's rate a stream frame would add more
    // delay than it buys: a refresh, as before (40 fps on 100 Hz, 10 fps on 60 Hz).
    Timing between;
    between.configure(Timing::Mode::Smoothness, 10 * ms);
    between.setStreamInterval(25 * ms);
    between.observeVsync(epoch);
    assert(between.plan(1'000'000, epoch + ms).targetNs == epoch + 20 * ms);
    Timing tenFps;
    tenFps.configure(Timing::Mode::CapFps, 16'666'667);
    tenFps.setStreamInterval(100 * ms);
    tenFps.observeVsync(epoch);
    assert(tenFps.plan(1'000'000, epoch + ms).targetNs == epoch + 33'333'334);

    // An interval no stream has keeps a refresh, as before one was given.
    Timing unknown;
    unknown.configure(Timing::Mode::Smoothness, 10 * ms);
    unknown.setStreamInterval(0);
    unknown.observeVsync(epoch);
    assert(unknown.plan(1'000'000, epoch + ms).targetNs == epoch + 20 * ms);
}

static void testFractionalCadenceDoesNotAccumulateRounding() {
    Timing timing;
    constexpr int64_t period = 8'333'333;
    timing.configure(Timing::Mode::Balanced, period);
    timing.observeVsync(epoch);
    for (int64_t frame = 0; frame < 1000; ++frame) {
        const int64_t hostUs = 100'000'000 + frame * 16'683;
        const int64_t ready = epoch + ms + frame * 16'683'000;
        const int64_t ideal = epoch + 3 * ms + frame * 16'683'000;
        const auto planned = timing.plan(hostUs, ready);
        assert(planned.targetNs >= ideal);
        assert(planned.targetNs - ideal < period);
        assert((planned.targetNs - epoch) % period == 0);
    }
}

static void testPauseReversalAndLateRecovery() {
    Timing timing;
    timing.configure(Timing::Mode::Smoothness, 10 * ms);
    timing.observeVsync(epoch);
    auto first = timing.plan(1'000'000, epoch + ms);
    timing.recordPresent(1, first, first.submitNs);
    auto resumed = timing.plan(1'300'000, epoch + 301 * ms);
    assert(resumed.targetNs >= epoch + 301 * ms);
    assert(resumed.targetNs <= epoch + 331 * ms);
    assert(timing.pendingCount() == 0);
    timing.feedback(1, epoch + 100 * ms, epoch + 100 * ms, 0);
    assert(timing.phaseNs() == epoch); // Old swap/pause feedback cannot move phase.

    auto reversed = timing.plan(50, epoch + 311 * ms);
    assert(reversed.targetNs <= epoch + 341 * ms);
    auto jump = timing.plan(9'000'000'000, epoch + 321 * ms);
    assert(jump.targetNs <= epoch + 351 * ms);
    // A short burst of lateness gets a current deadline, never an accumulating
    // number of missed refresh intervals carried from previous display deadlines.
    auto late = timing.plan(9'000'010'000, epoch + 380 * ms);
    assert(late.submitNs >= epoch + 380 * ms);
    assert(late.targetNs <= epoch + 410 * ms);
}

static void deliver(Timing &timing, uint32_t id, int64_t neededNs, int64_t compositorDelayNs = 0) {
    const int64_t ready = epoch + ms + int64_t(id) * 10 * ms;
    const auto planned = timing.plan(1'000'000 + int64_t(id) * 10'000, ready);
    const int64_t submitted = planned.submitNs;
    timing.recordPresent(id, planned, submitted);
    // Simulated compositor: choose its first refresh after rendering is ready,
    // then report the remaining margin to the earliest possible presentation.
    const int64_t workReady = submitted + neededNs;
    const int64_t earliest = epoch + ((workReady - epoch + 10 * ms - 1) / (10 * ms)) * 10 * ms;
    timing.feedback(id, earliest + compositorDelayNs, earliest, earliest - workReady);
}

static void testFeedbackAdaptsLeadAndRejectsAnIsolatedStall() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.observeVsync(epoch);
    for (uint32_t id = 1; id <= 40; ++id) deliver(timing, id, 5 * ms);
    assert(timing.leadNs() == 5 * ms + ms / 2);
    deliver(timing, 41, 15 * ms);
    assert(timing.leadNs() == 5 * ms + ms / 2);
    // The compositor may show an already-ready image later. Its earliest time and
    // margin, rather than that unrelated delay, must determine rendering lead.
    for (uint32_t id = 42; id <= 81; ++id) deliver(timing, id, 5 * ms, 20 * ms);
    assert(timing.leadNs() == 5 * ms + ms / 2);
    for (uint32_t id = 82; id <= 490; ++id) deliver(timing, id, ms / 2);
    assert(timing.leadNs() == ms); // Sustained easier work gives latency back.
    assert(timing.pendingCount() == 0);
}

static void testClockPriorityModeChangesAndInvalidFeedback() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.observeVsync(epoch);
    auto planned = timing.plan(1'000'000, epoch + ms);
    timing.recordPresent(1, planned, planned.submitNs);
    timing.feedback(1, epoch + 10 * ms, epoch + 10 * ms, ms);
    assert(timing.phaseNs() == epoch + 10 * ms);
    timing.observeVsync(epoch + 20 * ms + ms / 2);
    assert(timing.phaseNs() == epoch + 10 * ms); // Presentation clock is fresher.
    timing.observeVsync(epoch + 600 * ms);
    assert(timing.phaseNs() == epoch + 600 * ms); // Reports disappeared; fallback resumes.
    timing.observeVsync(epoch + 590 * ms);
    assert(timing.phaseNs() == epoch + 600 * ms);

    planned = timing.plan(1'010'000, epoch + 11 * ms);
    timing.recordPresent(2, planned, planned.submitNs);
    timing.feedback(2, planned.submitNs + 251 * ms, planned.submitNs + 251 * ms, 0);
    assert(timing.phaseNs() == epoch + 600 * ms);
    timing.setRefreshPeriod(8 * ms);
    assert(timing.periodNs() == 8 * ms && timing.phaseNs() == 0);
    assert(timing.pendingCount() == 0);
    timing.setRefreshPeriod(0);
    timing.setRefreshPeriod(std::numeric_limits<int64_t>::max());
    assert(timing.periodNs() == 8 * ms);
    timing.configure(Timing::Mode::Immediate, 8 * ms);
    assert(!timing.plan(1'020'000, epoch + 21 * ms).paced);
}

static void testZeroMarginDoesNotInventRenderWork() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.observeVsync(epoch);
    for (uint32_t id = 1; id <= 40; ++id) {
        auto planned = timing.plan(1'000'000 + int64_t(id) * 10'000,
                epoch + ms + int64_t(id) * 10 * ms);
        timing.recordPresent(id, planned, planned.submitNs);
        timing.feedback(id, planned.targetNs, planned.targetNs, 0);
        assert(timing.phaseNs() == planned.targetNs);
        assert(timing.leadNs() == 2 * ms);
    }
}

static void testBoundedMissingReportsAndExtremeInputs() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.observeVsync(epoch);
    for (uint32_t id = 1; id <= 1000; ++id) {
        const auto planned = timing.plan(1'000'000 + int64_t(id) * 10'000,
                epoch + int64_t(id) * 10 * ms);
        timing.recordPresent(id, planned, planned.submitNs);
        assert(timing.pendingCount() <= 64);
    }
    timing.feedback(1, epoch + 10 * ms, epoch + 10 * ms, 0);
    assert(timing.pendingCount() == 64); // Forgotten id cannot consume a newer record.
    auto hugeHost = timing.plan(std::numeric_limits<int64_t>::max(), epoch + 11'000 * ms);
    assert(hugeHost.paced && hugeHost.targetNs < epoch + 11'050 * ms);
    auto invalidNow = timing.plan(1, std::numeric_limits<int64_t>::max());
    assert(!invalidNow.paced);
    timing.reset();
    assert(timing.pendingCount() == 0 && timing.phaseNs() == 0);
}

static Timing timingWithSlowInitialFrame(Timing::Mode mode = Timing::Mode::Balanced) {
    Timing t;
    t.configure(mode, 10 * ms);
    t.observeVsync(epoch);
    t.plan(1'000'000, epoch + 30 * ms);
    return t;
}

static void sustainedImprovementPreservesModeCushion() {
    for (auto mode : {Timing::Mode::Balanced, Timing::Mode::CapFps, Timing::Mode::Smoothness}) {
        auto t = timingWithSlowInitialFrame(mode);
        const int64_t cushion = mode == Timing::Mode::Balanced ? 0 : 10 * ms;
        for (int i = 0; i < 30; ++i) {
            const int64_t host = 1'100'000 + i * 10'000;
            const int64_t ready = epoch + (110 + i * 10) * ms;
            const auto p = t.plan(host, ready);
            const int64_t expectedAhead = (i < 7 ? 22 * ms : 2 * ms) + cushion;
            assert(p.idealNs - ready == expectedAhead);
            assert(p.targetNs >= ready + t.leadNs());
            assert(p.targetNs - p.idealNs < t.periodNs());
        }
        assert(t.periodNs() == 10 * ms && t.leadNs() == 2 * ms && t.phaseNs() == epoch);
    }
}

static void burstsAndRepeatedPlansDoNotCountAsSustained() {
    auto t = timingWithSlowInitialFrame();
    for (int i = 0; i < 7; ++i) {
        const int64_t host = 1'100'000 + i * 10'000;
        const int64_t ready = epoch + (110 + i * 10) * ms;
        const auto p = t.plan(host, ready);
        assert(p.idealNs - ready == 22 * ms);
        for (int repeat = 0; repeat < 20; ++repeat) {
            const auto again = t.plan(host, ready + 90 * ms);
            assert(again.submitNs == p.submitNs && again.idealNs == p.idealNs);
        }
    }
    // A normal-latency arrival clears the entire run, rather than accumulating
    // evidence across unrelated network bursts.
    const auto normal = t.plan(1'170'000, epoch + 200 * ms);
    assert(normal.idealNs == epoch + 202 * ms);
    for (int i = 0; i < 7; ++i) {
        const int64_t ready = epoch + (210 + i * 10) * ms;
        const auto p = t.plan(1'200'000 + i * 10'000, ready);
        assert(p.idealNs - ready == 22 * ms);
    }
    const auto recovered = t.plan(1'270'000, epoch + 280 * ms);
    assert(recovered.idealNs == epoch + 282 * ms);
}

static void pausesAndModeChangesDiscardOldEvidence() {
    auto t = timingWithSlowInitialFrame();
    for (int i = 0; i < 7; ++i) t.plan(1'100'000 + i * 10'000, epoch + (110 + i * 10) * ms);
    const auto resumed = t.plan(1'500'000, epoch + 510 * ms);
    assert(resumed.idealNs == epoch + 512 * ms);
    const auto next = t.plan(1'510'000, epoch + 520 * ms);
    assert(next.idealNs == epoch + 522 * ms);
    t.setRefreshPeriod(20 * ms);
    const auto changed = t.plan(1'520'000, epoch + 530 * ms);
    assert(changed.idealNs == epoch + 532 * ms && t.periodNs() == 20 * ms);
    const auto reversed = t.plan(12, epoch + 540 * ms);
    assert(reversed.idealNs == epoch + 542 * ms);
}

static void ordinaryJitterAndImmediateModeStayUnchanged() {
    auto t = timingWithSlowInitialFrame();
    for (int i = 0; i < 300; ++i) {
        const int64_t ready = epoch + (130 + i * 10 + (i % 2 ? 3 : -3)) * ms;
        const auto p = t.plan(1'100'000 + i * 10'000, ready);
        assert(p.idealNs == epoch + (132 + i * 10) * ms);
    }
    auto immediate = timingWithSlowInitialFrame(Timing::Mode::Immediate);
    for (int i = 0; i < 30; ++i) {
        const int64_t ready = epoch + (110 + i * 10) * ms;
        const auto p = immediate.plan(1'100'000 + i * 10'000, ready);
        assert(!p.paced && p.submitNs == ready && p.desiredPresentNs == 0 && p.idealNs == 0);
    }
}

static void fractionalCadenceRemainsStableAfterRecovery() {
    Timing t;
    constexpr int64_t period = 8'333'333;
    t.configure(Timing::Mode::Balanced, period);
    t.observeVsync(epoch);
    t.plan(1'000'000, epoch + 30 * ms);
    for (int i = 0; i < 1000; ++i) {
        const int64_t deltaUs = 100'000 + int64_t(i) * 16'683;
        const int64_t ready = epoch + deltaUs * 1000 + 6 * ms;
        const auto p = t.plan(1'000'000 + deltaUs, ready);
        assert(p.idealNs - ready == (i < 7 ? 26 * ms : 2 * ms));
        assert(p.targetNs >= p.idealNs && p.targetNs - p.idealNs < period);
        assert((p.targetNs - epoch) % period == 0);
    }
}

static void recoveryPreservesLearnedLeadPhaseAndPendingFeedback() {
    auto t = timingWithSlowInitialFrame();
    // Teach a 5 ms rendering requirement, rather than relying on the initial lead.
    for (uint32_t id = 1; id <= 40; ++id) {
        const auto p = t.plan(1'000'000 + int64_t(id) * 10'000, epoch + (30 + int64_t(id) * 10) * ms);
        t.recordPresent(id, p, p.submitNs);
        const int64_t workReady = p.submitNs + 5 * ms;
        const int64_t earliest = epoch + ((workReady - epoch + 10 * ms - 1) / (10 * ms)) * (10 * ms);
        t.feedback(id, earliest, earliest, earliest - workReady);
    }
    assert(t.leadNs() == 5 * ms + ms / 2);
    t.observeVsync(epoch + 1000 * ms);
    const auto first = t.plan(2'000'000, epoch + 1000 * ms);
    t.recordPresent(100, first, first.submitNs);
    const auto phase = t.phaseNs();
    for (int i = 0; i < 8; ++i) {
        const int64_t ready = epoch + (1080 + i * 10) * ms;
        const auto p = t.plan(2'100'000 + i * 10'000, ready);
        assert(t.leadNs() == 5 * ms + ms / 2 && t.phaseNs() == phase && t.pendingCount() == 1);
        if (i == 7) assert(p.idealNs - ready == t.leadNs());
    }
    t.feedback(100, first.targetNs, first.targetNs, ms);
    assert(t.pendingCount() == 0 && t.phaseNs() == first.targetNs);
}

static void testRecoveryKeepsPresentationThroughput() {
    constexpr int64_t period = 8'333'333;
    constexpr int frames = 4800;
    struct Frame { int64_t hostUs, readyNs; };
    std::vector<Frame> input;
    for (int i = 0; i < frames; ++i) {
        const int64_t hostDeltaUs = int64_t(i) * 25'000 / 3;
        // At ten seconds, arrival/decode latency improves from 30 ms
        // to 6 ms over 48 frames. Completions remain ordered and 120 Hz input
        // continues; there are no host pauses, clock jumps or display changes.
        const int64_t reduction = std::min(std::max(i - 1200, 0), 48) * (ms / 2);
        input.push_back({100'000'000 + hostDeltaUs, epoch + hostDeltaUs * 1000 + 30 * ms - reduction});
        if (i) assert(input[i].readyNs > input[i - 1].readyNs);
    }
    Timing timing;
    timing.configure(Timing::Mode::Balanced, period);
    timing.observeVsync(epoch);
    int latest = -1, consumed = -1;
    int64_t now = input.front().readyNs;
    int stableBefore = 0, stableAfter = 0;
    double afterDelayMs = 0;
    while (consumed < frames - 1) {
        if (latest <= consumed) now = std::max(now, input[consumed + 1].readyNs);
        while (latest + 1 < frames && input[latest + 1].readyNs <= now) ++latest;
        assert(latest > consumed);
        const auto &frame = input[latest];
        consumed = latest;
        const auto plan = timing.plan(frame.hostUs, frame.readyNs);
        now = std::max(now, plan.submitNs);
        if (now >= epoch + 2'000 * ms && now < epoch + 9'000 * ms) ++stableBefore;
        if (now >= epoch + 20'000 * ms && now < epoch + 35'000 * ms) {
            ++stableAfter;
            afterDelayMs += double(now - frame.readyNs) / ms;
        }
        now += 50'000; // Bounded CPU submit / present overhead, no blocking GPU work.
    }
    const double beforeFps = stableBefore / 7.0;
    const double afterFps = stableAfter / 15.0;
    assert(beforeFps > 119 && beforeFps < 121);
    assert(afterFps > 119 && afterFps < 121);
    assert(afterDelayMs / stableAfter < 10);
    assert(timing.periodNs() == period);
}

// Stands in for the shared present clock (Real VRR): holds every frame for holdUs after it is
// ready, or answers fixedUs when `fixed`, and keeps what it was last asked.
struct FakeClock {
    uint64_t holdUs = 0;
    bool fixed = false;
    uint64_t fixedUs = 0;
    int calls = 0;
    uint32_t rtp = 0;
    uint64_t readyUs = 0;
};

static uint64_t fakeSchedule(void *context, uint32_t rtp, uint64_t readyUs) {
    auto &clock = *static_cast<FakeClock *>(context);
    ++clock.calls;
    clock.rtp = rtp;
    clock.readyUs = readyUs;
    return clock.fixed ? clock.fixedUs : readyUs + clock.holdUs;
}

static Timing hostTimes(FakeClock &clock) {
    Timing timing;
    timing.configure(Timing::Mode::HostTimes, 10 * ms);
    timing.setHostSchedule(fakeSchedule, &clock);
    // A vsync sample is still noted; it must not pull the frames onto its grid.
    timing.observeVsync(epoch);
    return timing;
}

static void testHostTimesShowFramesAtTheClocksTime() {
    FakeClock clock;
    clock.holdUs = 3'000;
    auto timing = hostTimes(clock);
    // One second of host time is 90000 RTP ticks; the ready time goes over in microseconds.
    const auto first = timing.plan(1'000'000, epoch + ms + 250);
    assert(clock.calls == 1 && clock.rtp == 90'000 && clock.readyUs == 1'001'000);
    assert(first.paced && first.targetNs == epoch + 4 * ms);
    assert(first.desiredPresentNs == first.targetNs && first.idealNs == first.targetNs);
    assert((first.targetNs - epoch) % (10 * ms) != 0);  // The clock's time, not the next vsync.
    assert(first.submitNs == epoch + 2 * ms);            // The compositor lead before it.

    const auto second = timing.plan(1'008'333, epoch + 9 * ms + ms / 2);
    assert(clock.calls == 2 && clock.rtp == 90'750 && clock.readyUs == 1'009'500);
    assert(second.paced && second.targetNs == epoch + 12 * ms + ms / 2);
    assert(second.submitNs == second.targetNs - timing.leadNs());

    // Asking again for the same frame neither moves its time nor counts it in the clock twice.
    const auto repeated = timing.plan(1'008'333, epoch + 50 * ms);
    assert(clock.calls == 2);
    assert(repeated.targetNs == second.targetNs && repeated.submitNs == second.submitNs);
}

static void testHostTimesNeverSubmitBeforeTheFrameIsReady() {
    FakeClock clock;
    auto timing = hostTimes(clock);
    // On time: shown when it is ready, to the nanosecond, and still a paced frame that keeps its
    // place in the order.
    const int64_t ready = epoch + ms + 250;
    const auto onTime = timing.plan(1'000'000, ready);
    assert(onTime.paced && onTime.targetNs == ready && onTime.desiredPresentNs == ready);
    assert(onTime.submitNs == ready);

    // A hold shorter than the compositor lead: handed over at once, for the clock's time.
    clock.holdUs = 500;
    const int64_t next = epoch + 11 * ms + 250;
    const auto shortHold = timing.plan(1'010'000, next);
    assert(shortHold.targetNs == epoch + 11 * ms + ms / 2);
    assert(shortHold.submitNs == next);
}

static void testHostTimesGiveTheClockTheRtpTimestamp() {
    FakeClock clock;
    auto timing = hostTimes(clock);
    int64_t ready = epoch;
    // presentationTimeUs is floor(rtp * 100 / 9); every timestamp comes back, up to the wrap.
    for (uint32_t rtp : {1u, 2u, 89'999u, 90'000u, 90'001u, 123'456'789u, 0x7fffffffu, 0x80000000u,
                         0xfffffffeu, 0xffffffffu}) {
        const int64_t hostUs = int64_t(uint64_t(rtp) * 100 / 9);
        ready += 10 * ms;
        assert(timing.plan(hostUs, ready).paced);
        assert(clock.rtp == rtp);
    }
    assert(clock.calls == 10);
}

static void testHostTimesWithoutATimestampOrAClockShowFramesAsTheyArrive() {
    FakeClock clock;
    clock.holdUs = 3'000;
    auto timing = hostTimes(clock);
    for (int64_t hostUs : {int64_t(0), int64_t(-5)}) {
        const auto absent = timing.plan(hostUs, epoch + ms);
        assert(!absent.paced && absent.submitNs == epoch + ms && absent.desiredPresentNs == 0);
    }
    assert(clock.calls == 0);
    assert(timing.plan(1'000'000, epoch + 2 * ms).paced);

    timing.setHostSchedule(nullptr, nullptr);
    const auto unscheduled = timing.plan(1'010'000, epoch + 12 * ms);
    assert(!unscheduled.paced && unscheduled.submitNs == epoch + 12 * ms);
    assert(unscheduled.desiredPresentNs == 0 && clock.calls == 1);
}

static void testHostTimesBoundTheAnswerAndExtremeInputs() {
    FakeClock clock;
    clock.fixed = true;
    auto timing = hostTimes(clock);
    // An answer that cannot be a schedule holds the frame 100 ms at most, without overflow.
    clock.fixedUs = std::numeric_limits<uint64_t>::max();
    const auto far = timing.plan(1'000'000, epoch + ms);
    assert(far.paced && far.targetNs == epoch + 101 * ms);
    assert(far.submitNs == far.targetNs - timing.leadNs());
    // An answer before the frame was ready shows it when it is ready.
    clock.fixedUs = 0;
    const int64_t ready = epoch + 111 * ms + 7;
    const auto early = timing.plan(1'110'000, ready);
    assert(early.paced && early.targetNs == ready && early.submitNs == ready);

    clock.fixed = false;
    clock.holdUs = 1'000;
    const auto hugeHost = timing.plan(std::numeric_limits<int64_t>::max(), epoch + 121 * ms);
    assert(hugeHost.paced && hugeHost.targetNs == epoch + 122 * ms);
    const int calls = clock.calls;
    const auto invalidNow = timing.plan(1, std::numeric_limits<int64_t>::max());
    assert(!invalidNow.paced && clock.calls == calls);
}

static void testHostTimesUseTheLearnedCompositorLead() {
    FakeClock clock;
    clock.holdUs = 8'000;
    auto timing = hostTimes(clock);
    // The compositor's feedback teaches the lead as in the grid modes; it moves when the frame
    // is handed over, never the time it asks for.
    for (uint32_t id = 1; id <= 40; ++id) deliver(timing, id, 5 * ms);
    assert(timing.leadNs() == 5 * ms + ms / 2 && timing.pendingCount() == 0);
    const int64_t ready = epoch + 411 * ms;
    const auto planned = timing.plan(1'410'000, ready);
    assert(planned.targetNs == ready + 8 * ms);
    assert(planned.submitNs == planned.targetNs - (5 * ms + ms / 2));

    // A new swapchain forgets the cached plan (the renderer resets the clock alongside), so the
    // same frame is scheduled afresh.
    const int calls = clock.calls;
    timing.reset();
    assert(timing.plan(1'410'000, ready).targetNs == ready + 8 * ms && clock.calls == calls + 1);
}

// Balanced with a hold: a picture ready somewhat late still gets the refresh its host time gives.
static void testHeldPicturesKeepTheirRefreshThroughJitter() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    const int64_t jitter[] = {0, 7, 1, 8, 3, 5, 6};
    int64_t last = 0;
    for (int i = 0; i < 70; ++i) {
        const int64_t ready = epoch + i * 10 * ms + jitter[i % 7] * ms + ms;
        const auto planned = timing.plan(1'000'000 + i * 10'000, ready);
        assert(planned.paced && planned.targetNs % (10 * ms) == 0);
        assert(planned.submitNs >= ready && planned.desiredPresentNs == planned.targetNs - 5 * ms);
        assert(planned.targetNs - ready >= timing.leadNs() - 3 * ms / 2);
        assert(planned.targetNs - ready <= timing.leadNs() + 15 * ms);
        // The second moves to the refresh the latest of them needs, and all others stay there.
        assert(i == 0 || planned.targetNs == last + (i == 1 ? 20 : 10) * ms);
        last = planned.targetNs;
        const auto again = timing.plan(1'000'000 + i * 10'000, ready + 40 * ms);
        assert(again.targetNs == last && again.submitNs == planned.submitNs);
    }
}

// 60 fps on 120 Hz: two refreshes each. A lost picture leaves its refreshes to the one before.
static void testHeldPicturesKeepTheHostsCadence() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8'333'333);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    int64_t last = 0;
    for (int i = 0; i < 30; ++i) {
        if (i == 12) continue;
        const auto planned = timing.plan(1'000'000 + i * 16'667, epoch + i * 16'666'667 + ms);
        const int64_t refreshes = i == 13 ? 4 : 2;
        if (i > 0) assert(planned.targetNs - last > (refreshes * 8'333'333) - ms &&
                          planned.targetNs - last < (refreshes * 8'333'333) + ms);
        last = planned.targetNs;
    }
}

static void testAHeldPictureTooLateMovesOnAndAPauseStartsAnew() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    const auto first = timing.plan(1'000'000, epoch + ms);
    assert(first.targetNs == epoch + 20 * ms);
    // 25 ms late: the refresh it can still make, and the next follows from there.
    const auto late = timing.plan(1'010'000, epoch + 36 * ms);
    assert(late.targetNs == epoch + 60 * ms);
    const auto next = timing.plan(1'020'000, epoch + 41 * ms);
    assert(next.targetNs == epoch + 70 * ms);
    // Three that come at once: up to two refreshes early wait their turn, a third takes the place of the
    // one before, as the compositor shows none sooner than that.
    assert(timing.plan(1'030'000, epoch + 44 * ms).targetNs == epoch + 80 * ms);
    assert(timing.plan(1'040'000, epoch + 44 * ms).targetNs == epoch + 80 * ms);
    const auto after = timing.plan(3'000'000, epoch + 2'001 * ms);
    assert(after.targetNs == epoch + 2'020 * ms);
    // Without a host time or a display phase it is shown as it comes.
    assert(!timing.plan(0, epoch + 2'002 * ms).paced);
}

// After a hitch the pictures are a refresh later than they need to be, and move back once that is sure.
static void testHeldPicturesGiveBackTheDelayOfAHitch() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    int64_t last = 0;
    int doubled = 0;
    int replaced = 0;
    for (int i = 0; i < 200; ++i) {
        const int64_t ready = epoch + i * 10 * ms + 2 * ms + (i == 50 ? 9 * ms : 0);
        const auto planned = timing.plan(1'000'000 + i * 10'000, ready);
        if (i > 0 && planned.targetNs == last + 20 * ms) ++doubled;
        if (i > 0 && planned.targetNs == last) {
            ++replaced;
            assert(i == 50 + 31);
        }
        last = planned.targetNs;
    }
    assert(doubled == 1 && replaced == 1);
    assert(last == epoch + 199 * 10 * ms + 20 * ms);
}

// It takes 300 ms of pictures, at the stream's own rate and on a screen twice as fast.
static void testTheDelayIsGivenBackAfterAsLongOnAFastScreen() {
    for (int refreshes : {1, 2}) {
        Timing timing;
        timing.configure(Timing::Mode::Balanced, 10 * ms);
        timing.setStreamInterval(refreshes * 10 * ms);
        timing.holdRefreshes(true);
        timing.observeVsync(epoch);
        int sooner = 0;
        int64_t last = 0;
        for (int i = 0; i < 80; ++i) {
            const int64_t ready = epoch + i * refreshes * 10 * ms + 2 * ms + (i == 10 ? 9 * ms : 0);
            const auto planned = timing.plan(1'000'000 + i * refreshes * 10'000, ready);
            if (i > 0 && planned.targetNs == last + (refreshes - 1) * 10 * ms) {
                assert(sooner == 0);
                sooner = i;
            }
            last = planned.targetNs;
        }
        assert(sooner == (refreshes == 1 ? 41 : 26));
    }
}

// Low latency stays with the window: each picture as it comes, and nothing is learned for a hold.
static void testLowLatencyHasNoLayerAndHoldsNothing() {
    using Mode = Timing::Mode;
    static_assert(Timing::usesLayer(Mode::Balanced, false) && Timing::usesLayer(Mode::Immediate, true));
    static_assert(!Timing::usesLayer(Mode::Immediate, false));
    for (auto mode : {Mode::CapFps, Mode::Smoothness, Mode::HostTimes}) assert(!Timing::usesLayer(mode, false));
    Timing timing;
    timing.configure(Mode::Immediate, 8 * ms);
    timing.setStreamInterval(8 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch + 5 * ms);
    for (int i = 0; i < 600; ++i) {
        const int64_t ready = epoch + i * 8 * ms + i % 10 * ms;
        const auto planned = timing.plan(1'000'000 + i * 8'000, ready);
        assert(!planned.paced && planned.submitNs == ready && timing.networkHoldNs() == 0);
    }
}

// A slow display's half refresh is more than the draw needs: 60 Hz keeps 4.2 ms for it, not 8.3.
static void testTheHeldLeadDoesNotGrowWithTheRefresh() {
    for (int64_t period : {4 * ms, 8 * ms, 16 * ms}) {
        Timing timing;
        timing.configure(Timing::Mode::Balanced, period);
        timing.holdRefreshes(true);
        assert(timing.leadNs() == period + std::min(period / 2, 42 * ms / 10));
    }
}

static void testHoldingLearnsADisplayThatNeedsLonger() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    const int64_t before = timing.leadNs();
    assert(before == 12 * ms && !timing.phaseMeasured());
    // One in ten a refresh late changes nothing, one in five does, up to one refresh more.
    auto window = [&](int every) {
        for (int i = 0; i < 64; ++i) {
            const int64_t target = epoch + i * 8 * ms;
            timing.observeShown(target, i % every == 0 ? target + 8 * ms : target);
        }
    };
    window(10);
    assert(timing.leadNs() == before && timing.phaseMeasured());
    window(5);
    assert(timing.leadNs() == before + 2 * ms);
    for (int i = 0; i < 10; ++i) window(2);
    assert(timing.leadNs() == before + 8 * ms);
    timing.holdRefreshes(false);
    assert(timing.leadNs() < before);
    timing.holdRefreshes(true);
    timing.reset();
    assert(timing.leadNs() == before);
}

// What a hitch or a hot device added goes again, and is tried more rarely where it was needed.
static void testHoldingGivesTheAddedDelayBack() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    const int64_t before = timing.leadNs();
    int64_t frame = 0;
    auto windows = [&](int count, int every) {
        for (int i = 0; i < count * 64; ++i, ++frame) {
            const int64_t target = epoch + frame * 8 * ms;
            timing.observeShown(target, every > 0 && i % every == 0 ? target + 8 * ms : target);
        }
    };
    windows(2, 4);
    assert(timing.leadNs() == before + 4 * ms);
    windows(15, 0);
    assert(timing.leadNs() == before + 4 * ms);
    windows(1, 0);
    assert(timing.leadNs() == before + 2 * ms);
    // It was needed: twice as long until the next try. One in ten late is no time to try.
    windows(1, 4);
    assert(timing.leadNs() == before + 4 * ms);
    windows(40, 10);
    assert(timing.leadNs() == before + 4 * ms);
    windows(31, 0);
    assert(timing.leadNs() == before + 4 * ms);
    windows(1, 0);
    assert(timing.leadNs() == before + 2 * ms);
    windows(32, 0);
    assert(timing.leadNs() == before);
    windows(100, 0);
    assert(timing.leadNs() == before);
    // Another refresh rate starts anew
    windows(1, 4);
    assert(timing.leadNs() == before + 2 * ms);
    timing.setRefreshPeriod(16 * ms);
    assert(timing.leadNs() == 16 * ms + 42 * ms / 10);
}

// The network's pictures as `late(i)` ms after the PC's times. Returns how many were not a stream frame after the last.
template <class Late>
static int receive(Timing &timing, int &frame, int count, int64_t streamUs, Late late) {
    int uneven = 0;
    int64_t last = 0;
    int64_t ready = 0;
    for (const int end = frame + count; frame < end; ++frame) {
        ready = std::max(ready, epoch + frame * streamUs * 1000 + int64_t(late(frame) * double(ms)));
        const auto planned = timing.plan(1'000'000 + frame * streamUs, ready);
        assert(planned.targetNs - ready >= timing.leadNs() - 3 * ms / 2);
        // With the compositor at most two refreshes sooner than it must be
        assert(planned.submitNs == ready ||
               planned.submitNs == planned.targetNs - timing.leadNs() - 3 * ms / 2 - 2 * timing.periodNs());
        if (last != 0 && planned.targetNs - last != streamUs * 1000) ++uneven;
        last = planned.targetNs;
    }
    return uneven;
}

static const auto calm = [](int i) { return 1 + i % 3 * 0.5; };
// One in ten 6 ms late
static const auto restless = [](int i) { return i % 10 == 4 ? 7.0 : calm(i); };

// Pictures that keep coming late are waited for, so they no longer miss their refresh. On a calm network
// nothing is, and a rare late one changes nothing.
static void testHeldPicturesWaitForARestlessNetwork() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.setStreamInterval(8 * ms);
    timing.holdRefreshes(true);
    // Between two refreshes, so that the hold decides which one it is
    timing.observeVsync(epoch + 5 * ms);
    int frame = 0;
    receive(timing, frame, 2000, 8000, calm);
    assert(timing.networkHoldNs() == 0);
    // It holds up the three after it too
    receive(timing, frame, 2000, 8000, [](int i) { return i % 200 == 0 ? 30.0 : calm(i); });
    assert(timing.networkHoldNs() == 0);
    receive(timing, frame, 1200, 8000, restless);
    assert(timing.networkHoldNs() == 4 * ms);
    // The first after a pause chooses its refresh with it
    frame += 200;
    const int64_t ready = epoch + frame * 8 * ms;
    const auto first = timing.plan(1'000'000 + frame * 8'000, ready);
    assert(first.targetNs - ready >= timing.leadNs() + timing.networkHoldNs());
    assert(first.targetNs - ready < timing.leadNs() + timing.networkHoldNs() + 8 * ms);
    ++frame;
    // Three quarters of a refresh at most
    const int64_t most = 6 * ms;
    receive(timing, frame, 2000, 8000, [](int i) { return i % 10 == 4 ? 40.0 : 1.0; });
    assert(timing.networkHoldNs() == most);
    // Calm again: it goes in steps, not at once
    receive(timing, frame, 1024 + 128, 8000, calm);
    assert(timing.networkHoldNs() >= most - 2 * ms);
    receive(timing, frame, 1024, 8000, calm);
    assert(timing.networkHoldNs() == 0);
}

// Over every way the stream can fall between the refreshes: the first late picture costs one
// uneven step, the later ones find the refresh it left spare. None is left once the hold has learned them.
static void testHeldPicturesStayEvenOnARestlessNetwork() {
    int before = 0;
    int after = 0;
    for (int64_t phase = 0; phase < 16; ++phase) {
        Timing timing;
        timing.configure(Timing::Mode::Balanced, 8 * ms);
        timing.setStreamInterval(8 * ms);
        timing.holdRefreshes(true);
        timing.observeVsync(epoch + phase * ms / 2);
        int frame = 0;
        before += receive(timing, frame, 250, 8000, restless);
        assert(timing.networkHoldNs() == 0);
        receive(timing, frame, 1000, 8000, restless);
        after += receive(timing, frame, 250, 8000, restless);
    }
    assert(before > 0 && before <= 16 && after == 0);
}

// On a screen faster than the stream too, and a reset forgets it.
static void testAFastScreenHoldsForTheNetworkToo() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.setStreamInterval(16 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch + 5 * ms);
    int frame = 0;
    receive(timing, frame, 1100, 16000, [](int i) { return i % 10 == 4 ? 14.0 : 1.0; });
    assert(timing.networkHoldNs() == 6 * ms);
    // Another refresh rate or stream starts anew
    timing.reset();
    assert(timing.networkHoldNs() == 0);
}

// With a picture for every refresh: the layer only on a calm network and a fast screen, else the window's
// queue. Learned while either shows them.
static void testARestlessNetworkIsLeftToTheWindow() {
    const auto pausesOf = [](double late) { return [late](int i) { return i % 50 == 0 ? late : calm(i); }; };
    const auto pauses = pausesOf(40);
    for (const bool held : {false, true}) {
        Timing timing;
        timing.configure(Timing::Mode::Balanced, 8 * ms);
        timing.setStreamInterval(8 * ms);
        timing.holdRefreshes(held);
        timing.observeVsync(epoch + 5 * ms);
        int frame = 0;
        const auto run = [&](int count, auto late) {
            int64_t ready = 0;
            for (const int end = frame + count; frame < end; ++frame) {
                ready = std::max(ready, epoch + frame * 8 * ms + int64_t(late(frame) * double(ms)));
                timing.plan(1'000'000 + frame * 8'000, ready);
                timing.plan(1'000'000 + frame * 8'000, ready + ms);  // asked again: no other picture
            }
        };
        // Nothing is known yet: as with the setting off
        run(250, calm);
        assert(!timing.layerBetter());
        run(10, calm);
        assert(timing.layerBetter());
        // One pause in a while changes nothing, pauses that come back do
        run(2000, [](int i) { return i % 1000 == 0 ? 25.0 : calm(i); });
        assert(timing.layerBetter());
        run(1100, pauses);
        assert(!timing.layerBetter());
        // Not again before the last pause is long over
        run(1024, calm);
        assert(!timing.layerBetter());
        run(1024, calm);
        assert(timing.layerBetter());
        // Most of a refresh late now and then is still calm, two refreshes and a little change nothing
        run(2200, pausesOf(20));
        assert(timing.layerBetter());
        run(2200, pausesOf(26));
        assert(timing.layerBetter());
        run(1100, pauses);
        assert(!timing.layerBetter());
        run(2200, pausesOf(26));
        assert(!timing.layerBetter());
        run(2200, pausesOf(20));
        assert(timing.layerBetter());
        timing.reset();
        assert(!timing.layerBetter());
    }
    // The stream's interval against the screen's: whether a calm and a restless network get the layer
    const int64_t fast = 8 * ms, slow = 16 * ms;
    const auto hz = [](int64_t rate) { return 1'000'000'000 / rate; };
    for (const auto &[period, interval, onCalm, onRestless] : {
             std::tuple{slow, slow, false, false}, std::tuple{fast, fast, true, false}, std::tuple{fast, int64_t(0), true, false},
             // Clocks that differ a little: still one for every refresh
             std::tuple{fast, fast + 30'000, true, false}, std::tuple{fast, fast - 30'000, true, false},
             // 116, 108 and 90 on 120: the queue runs empty by itself
             std::tuple{fast, fast * 103 / 100, false, false}, std::tuple{fast, fast * 111 / 100, false, false},
             std::tuple{fast, fast * 4 / 3, false, false},
             // 80 on 120 with either rounding of the refresh, 60 on 90, then 75 and 60 on 120
             std::tuple{hz(120), hz(80), false, false}, std::tuple{hz(120) + 1, hz(80), false, false},
             std::tuple{hz(120) - 9'000, hz(80), false, false}, std::tuple{hz(90), hz(60), false, false},
             std::tuple{hz(120), hz(75), true, true}, std::tuple{fast, slow, true, true}}) {
        Timing timing;
        timing.configure(Timing::Mode::Balanced, period);
        timing.setStreamInterval(interval);
        timing.holdRefreshes(true);
        timing.observeVsync(epoch + 5 * ms);
        const int64_t streamUs = (interval != 0 ? interval : fast) / 1000;
        int frame = 0;
        receive(timing, frame, 300, streamUs, calm);
        assert(timing.layerBetter() == onCalm);
        receive(timing, frame, 1100, streamUs, pauses);
        assert(timing.layerBetter() == onRestless);
    }
}

// Balanced in the window's queue though the layer could: as they come. Without the layer, and on it, paced as ever.
static void testBalancedPicturesGoToThePlainQueueAsTheyCome() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.setStreamInterval(8 * ms);
    timing.observeVsync(epoch + 5 * ms);
    const auto plan = [&](int i) { return timing.plan(1'000'000 + i * 8'000, epoch + i * 8 * ms + ms); };
    for (int i = 0; i < 20; ++i) assert(plan(i).paced);
    timing.queuePlainly(true);
    for (int i = 20; i < 40; ++i) {
        const auto planned = plan(i);
        assert(!planned.paced && planned.submitNs == epoch + i * 8 * ms + ms && planned.desiredPresentNs == 0);
    }
    timing.holdRefreshes(true);
    assert(plan(40).paced);
    timing.holdRefreshes(false);
    assert(!plan(41).paced);
    timing.queuePlainly(false);
    assert(plan(42).paced);

    // Only Balanced: the others keep their own times
    timing.configure(Timing::Mode::Smoothness, 8 * ms);
    timing.observeVsync(epoch + 5 * ms);
    timing.queuePlainly(true);
    assert(plan(43).paced);
}

// The PC's times jump: no picture was late for that.
static void testAJumpOfTheHostClockIsNoLatePicture() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.setStreamInterval(8 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch + 5 * ms);
    int frame = 0;
    receive(timing, frame, 600, 8000, calm);
    for (int i = 0; i < 600; ++i, ++frame) {
        timing.plan(900'000'000 + frame * 8'000, epoch + frame * 8 * ms + int64_t(calm(frame) * double(ms)));
        assert(timing.networkHoldNs() == 0);
    }
    timing.plan(std::numeric_limits<int64_t>::max(), epoch + frame * 8 * ms);
    assert(timing.networkHoldNs() == 0);
}

// What was added is gone and stays gone: another hitch much later is tried as early as the first one.
static void testANeedLongPastDoesNotSlowTheNextTry() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 8 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    const int64_t before = timing.leadNs();
    int64_t frame = 0;
    auto windows = [&](int count, int every) {
        for (int i = 0; i < count * 64; ++i, ++frame) {
            const int64_t target = epoch + frame * 8 * ms;
            timing.observeShown(target, every > 0 && i % every == 0 ? target + 8 * ms : target);
        }
    };
    windows(1, 4);
    windows(16, 0);
    assert(timing.leadNs() == before);
    windows(16, 0);
    windows(1, 4);
    assert(timing.leadNs() == before + 2 * ms);
    windows(16, 0);
    assert(timing.leadNs() == before);
}

// The compositor takes the pictures in turn, so none may ask for an earlier refresh than the last one.
static void testHeldRefreshesNeverGoBack() {
    Timing timing;
    timing.configure(Timing::Mode::Balanced, 10 * ms);
    timing.holdRefreshes(true);
    timing.observeVsync(epoch);
    int64_t last = 0;
    int64_t ready = 0;
    for (int i = 0; i < 400; ++i) {
        // Every so often some are held up on the way and then come together
        const int64_t stall = i % 40 < 5 ? (40 + i % 7) * ms : 0;
        ready = std::max(ready, epoch + (i - i % 40 % 5 * (stall ? 1 : 0)) * 10 * ms + stall + ms);
        const auto planned = timing.plan(1'000'000 + i * 10'000, ready);
        assert(planned.targetNs >= last && planned.targetNs >= ready + timing.leadNs() - 3 * ms / 2);
        last = planned.targetNs;
    }
    // And the delay of the last one is gone again
    assert(last - ready <= timing.leadNs() + 20 * ms);
}

int main() {
    testHeldPicturesWaitForARestlessNetwork();
    testHeldPicturesStayEvenOnARestlessNetwork();
    testAFastScreenHoldsForTheNetworkToo();
    testARestlessNetworkIsLeftToTheWindow();
    testBalancedPicturesGoToThePlainQueueAsTheyCome();
    testAJumpOfTheHostClockIsNoLatePicture();
    testANeedLongPastDoesNotSlowTheNextTry();
    testHoldingGivesTheAddedDelayBack();
    testHeldRefreshesNeverGoBack();
    testHeldPicturesKeepTheirRefreshThroughJitter();
    testHeldPicturesKeepTheHostsCadence();
    testAHeldPictureTooLateMovesOnAndAPauseStartsAnew();
    testHeldPicturesGiveBackTheDelayOfAHitch();
    testTheDelayIsGivenBackAfterAsLongOnAFastScreen();
    testLowLatencyHasNoLayerAndHoldsNothing();
    testTheHeldLeadDoesNotGrowWithTheRefresh();
    testHoldingLearnsADisplayThatNeedsLonger();
    testHostTimesShowFramesAtTheClocksTime();
    testHostTimesNeverSubmitBeforeTheFrameIsReady();
    testHostTimesGiveTheClockTheRtpTimestamp();
    testHostTimesWithoutATimestampOrAClockShowFramesAsTheyArrive();
    testHostTimesBoundTheAnswerAndExtremeInputs();
    testHostTimesUseTheLearnedCompositorLead();
    sustainedImprovementPreservesModeCushion();
    burstsAndRepeatedPlansDoNotCountAsSustained();
    pausesAndModeChangesDiscardOldEvidence();
    ordinaryJitterAndImmediateModeStayUnchanged();
    fractionalCadenceRemainsStableAfterRecovery();
    recoveryPreservesLearnedLeadPhaseAndPendingFeedback();
    testRecoveryKeepsPresentationThroughput();
    testHostCadenceAndIdempotence();
    testModesAndMissingHostClock();
    testSmoothModesKeepAStreamFrameOfJitter();
    testFractionalCadenceDoesNotAccumulateRounding();
    testPauseReversalAndLateRecovery();
    testFeedbackAdaptsLeadAndRejectsAnIsolatedStall();
    testClockPriorityModeChangesAndInvalidFeedback();
    testZeroMarginDoesNotInventRenderWork();
    testBoundedMissingReportsAndExtremeInputs();
}
