#include <algorithm>
#include <cassert>
#include <cstdint>
#include "../../main/jni/vulkan/draw_counts.h"
#include "../../main/jni/vulkan/frame_pacer.cpp"
#include "../../main/jni/vulkan/present_scheduler.cpp"

using namespace vkr;

constexpr int64_t kPeriodNs = 16'666'667;

static void neverShownPicturesAreCountedByReason() {
    DrawCounts counts;
    counts.queueOverflow();
    counts.pacerSkipped(0);
    counts.pacerSkipped(2);
    counts.drew(true, false);
    counts.drew(false, false);
    counts.drew(false, true);  // The stream ended
    counts.replacedUnpresented();
    counts.acquireTimedOut(false, false);
    counts.acquireTimedOut(true, false);  // A fill doesn't wait
    counts.acquireTimedOut(false, true);
    assert(!counts.presentsTimed());
    counts.timedPresent();

    const DrawCounts::Taken taken = counts.take();
    assert(taken.queueOverflows == 1 && taken.pacerSkips == 2 && taken.failedDraws == 2 && taken.acquireTimeouts == 1);
    const DrawCounts::Taken again = counts.take();
    assert(again.queueOverflows == 0 && again.pacerSkips == 0 && again.failedDraws == 0 && again.acquireTimeouts == 0);
    assert(counts.presentsTimed());
}

// What Android's loader (AOSP frameworks/native vulkan/libvulkan/swapchain.cpp, release branches
// 11 to 16) reports and returns for a FIFO swapchain, given the compositor's minimum undequeued
// buffers (`kept`). The renderer asks for max(minImageCount, wanted) images.
struct Loader {
    int apiLevel;
    uint32_t minImageCount;
    uint32_t requested;
    uint32_t images;
};

static Loader android(int release, uint32_t kept, uint32_t wanted) {
    Loader loader {};
    loader.apiLevel = release == 11 ? 30 : release == 12 ? 31 : release == 13 ? 33 : release == 14 ? 34 : 35;
    loader.minImageCount = release <= 12 ? 2 : release == 13 ? 3 : release == 14 ? kept + 1 : kept + 2;
    loader.requested = std::max(loader.minImageCount, wanted);
    loader.images = release == 12 ? std::max(kept + 2, loader.requested)
                    : release <= 14 ? loader.requested - 1 + kept
                                    : loader.requested;
    return loader;
}

// The longest delay that swapchain holds by the loader's own accounting: the images the renderer
// can have besides what the compositor keeps, less one to draw into, plus one (a delay of d has
// d - 1 frames waiting), less one more for a frame presented ahead waiting for its vsync
static int holds(const Loader& loader, uint32_t kept, bool presentAhead) {
    return static_cast<int>(loader.images) - static_cast<int>(kept) - (presentAhead ? 1 : 0);
}

static int maxDelayFor(const Loader& loader, bool presentAhead) {
    return PresentScheduler::maxDelayFor(loader.requested, loader.images, loader.minImageCount, loader.apiLevel,
                                         presentAhead);
}

// Late presents at the scheduler's own delay, the way the compositor reports a delay that is too
// short: each reaches the screen a vsync after the one asked for, and could not have been sooner
static void presentLate(PresentScheduler& scheduler, int count) {
    for (int i = 0; i < count; i++) {
        const int64_t vsyncNs = (i + 1) * kPeriodNs;
        const int delay = scheduler.delayVsyncs();
        const int64_t actualNs = vsyncNs + (delay + 1) * kPeriodNs;
        scheduler.onPresented(vsyncNs, delay, kPeriodNs, actualNs, actualNs, 0);
    }
}

int main() {
    neverShownPicturesAreCountedByReason();
    bool queued = false;
    assert(!firstPresent(false, queued)); // Out of date, the previous picture stays.
    assert(firstPresent(true, queued));   // Rebuilt, same picture.
    assert(!firstPresent(true, queued));  // Lens redraw.

    // A report across the low-word wrap identifies the pending present, but
    // untagged and late feedback must never discard the outstanding queue.
    constexpr uint64_t wrap = 1ULL << 32;
    assert(resolvePresentId(0, wrap - 2) == 0);
    assert(resolvePresentId(1, wrap - 2) == wrap + 1);
    assert(resolvePresentId(0xffff'ffffu, wrap + 1) == 0);
    assert(resolvePresentId(3, wrap + 3) == wrap + 3);
    assert(resolvePresentId(2, wrap + 3) == 0);
    // Both queued modes acquire and signal on every draw. Continuous refresh
    // only does so on its first draw, including after a surface rebuild.
    for (bool decoderWait : {false, true}) {
        const auto first = SwapchainDraw::plan(true, false, decoderWait);
        assert(!first.inPlace && first.transitionToShared);
        assert(first.firstWait == 0 && first.waitCount == (decoderWait ? 2u : 1u));
        assert(first.signalCount == 1);
        const auto redraw = SwapchainDraw::plan(true, true, decoderWait);
        assert(redraw.inPlace && !redraw.transitionToShared);
        assert(redraw.firstWait == 1 && redraw.waitCount == (decoderWait ? 1u : 0u));
        assert(redraw.signalCount == 0);
        for (bool presented : {false, true}) {
            const auto queued = SwapchainDraw::plan(false, presented, decoderWait);
            assert(!queued.inPlace && !queued.transitionToShared);
            assert(queued.firstWait == 0 && queued.waitCount == (decoderWait ? 2u : 1u));
            assert(queued.signalCount == 1);
        }
    }

    for (int release : {11, 12, 13, 14, 15, 16}) {
        for (uint32_t kept : {1u, 2u}) {
            // Frames shown at their vsync ask for 3 images: a cap of 2 on every release and
            // compositor (a cap of images - 2 was 1 with 3 images)
            const Loader atVsync = android(release, kept, 3);
            assert(maxDelayFor(atVsync, false) == 2);
            assert(holds(atVsync, kept, false) >= 2);

            // Frames presented ahead ask for 6, and so do the ones capped by maxImageCount
            const Loader ahead = android(release, kept, 6);
            const int cap = maxDelayFor(ahead, true);
            assert(cap >= 3);
            assert(cap <= holds(ahead, kept, true));
        }
    }
    // A driver that caps the swapchain at 4 images while frames are presented ahead (release 11,
    // the compositor keeping one): 4 images, a delay of 2, as the cap that first handled it had
    Loader capped {30, 2, 4, 4};
    assert(maxDelayFor(capped, true) == 2);
    // Release 15 with the compositor keeping two: 6 images hold a delay of 3 for frames presented ahead
    assert(maxDelayFor(android(15, 2, 6), true) == 3);
    // A front buffer, an unknown release and nonsense still give a delay the scheduler takes
    assert(PresentScheduler::maxDelayFor(1, 1, 1, 34, false) == PresentScheduler::kMinDelay);
    assert(PresentScheduler::maxDelayFor(3, 3, 2, 0, false) == 2);
    assert(PresentScheduler::maxDelayFor(0, 0, 0, 35, true) == PresentScheduler::kMinDelay);

    // The 3-image swapchain starts a frame out (one vsync, the minimum), and misses take it no
    // further than what the swapchain holds
    {
        PresentScheduler scheduler;
        assert(scheduler.delayVsyncs() == 1);
        scheduler.setMaxDelay(maxDelayFor(android(14, 1, 3), false));
        assert(scheduler.delayVsyncs() == 1);
        assert(scheduler.maxDelay() == 2);
        presentLate(scheduler, 200);
        assert(scheduler.delayVsyncs() == 2);
    }

    // With room for it, the same misses raise the delay as far as it goes
    {
        PresentScheduler scheduler;
        scheduler.setMaxDelay(maxDelayFor(android(14, 1, 6), true));
        presentLate(scheduler, 200);
        assert(scheduler.delayVsyncs() == PresentScheduler::kMaxDelay);
    }

    // A swapchain that holds less than the current delay clamps it
    {
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMinDelay);
        assert(scheduler.delayVsyncs() == 1);
    }

    // Hardware scanout phase alignment: when Choreographer's frameTimeNanos sits half a refresh
    // after hardware scanout (common on 120 Hz displays), desiredPresentNs() must still land
    // halfway between hardware scanouts rather than on a hardware vsync boundary.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kHwOriginNs = 1'000'000'000;
        const int64_t appOffsets[] = {
            0, 1'000'000, kPeriod120Ns / 2, kPeriod120Ns / 2 + 50'000, kPeriod120Ns * 3 / 4, kPeriod120Ns - 400'000
        };
        for (int64_t appOffset : appOffsets) {
            PresentScheduler scheduler;
            // Start without relying on Display.getAppVsyncOffsetNanos(): live actualPresentTime locks the phase.
            int64_t lastDesired = 0;
            for (int i = 0; i < 120; i++) {
                const int64_t hwVsyncNs = kHwOriginNs + i * kPeriod120Ns;
                const int64_t jitterNs = (i % 3 == 0 ? 250'000 : i % 3 == 1 ? -250'000 : 0);
                const int64_t choreoNs = hwVsyncNs + appOffset + jitterNs;
                const int delay = scheduler.delayVsyncs();
                const int64_t desiredNs = scheduler.desiredPresentNs(choreoNs, kPeriod120Ns);

                // Simulate SurfaceFlinger latching at the first hardware scanout >= desiredNs.
                const int64_t deltaFromOrigin = desiredNs - kHwOriginNs;
                const int64_t scanoutIdx = (deltaFromOrigin + kPeriod120Ns - 1) / kPeriod120Ns;
                const int64_t actualNs = kHwOriginNs + scanoutIdx * kPeriod120Ns;

                if (i >= 5) {
                    // Desired time stays centered near half a refresh before the target hardware scanout,
                    // well clear of both adjacent scanout boundaries despite +-250 us Choreographer jitter.
                    const int64_t distToScanout = actualNs - desiredNs;
                    assert(distToScanout >= kPeriod120Ns / 4 && distToScanout <= kPeriod120Ns * 3 / 4);
                    // Consecutive presents advance by exactly one refresh without skipping or colliding.
                    assert(std::llabs((desiredNs - lastDesired) - kPeriod120Ns) <= 700'000);
                }
                lastDesired = desiredNs;

                const int64_t alignedVsync = scheduler.hardwareVsyncNs(choreoNs, kPeriod120Ns);
                scheduler.observeHardwareVsync(choreoNs, actualNs, kPeriod120Ns);
                scheduler.onPresented(alignedVsync, delay, kPeriod120Ns, actualNs, actualNs, 0);
            }
            // No spurious misses once locked onto the true hardware phase.
            assert(scheduler.delayVsyncs() == 1);
        }
    }

    // Display.getAppVsyncOffsetNanos() centers even the very first present before feedback arrives,
    // and live actualPresentTime smoothly tracks a mid-stream dynamic SurfaceFlinger phase shift.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kHwOriginNs = 2'000'000'000;
        PresentScheduler scheduler;
        const int64_t firstChoreoNs = kHwOriginNs + kPeriod120Ns / 2;
        const PresentScheduler::PlannedPresent plan = scheduler.planPresent(firstChoreoNs, kPeriod120Ns, kPeriod120Ns / 2);
        // A frame out, it sits halfway between H_0 and H_1 (at H_1 - P/2), not on H_1.
        const int64_t targetH1 = kHwOriginNs + kPeriod120Ns;
        assert(std::llabs(plan.hwVsyncNs - kHwOriginNs) <= 2);
        assert(std::llabs(plan.desiredNs - (targetH1 - kPeriod120Ns / 2)) <= 2);

        // Lock at appOffset = P/2, then shift SurfaceFlinger's dynamic app offset by +2 ms mid-stream.
        for (int i = 0; i < 80; i++) {
            const int64_t offset = i < 20 ? kPeriod120Ns / 2 : kPeriod120Ns / 2 + 2'000'000;
            const int64_t hwVsyncNs = kHwOriginNs + i * kPeriod120Ns;
            const int64_t choreoNs = hwVsyncNs + offset;
            const int64_t desiredNs = scheduler.desiredPresentNs(choreoNs, kPeriod120Ns);
            const int64_t scanoutIdx = (desiredNs - kHwOriginNs + kPeriod120Ns - 1) / kPeriod120Ns;
            const int64_t actualNs = kHwOriginNs + scanoutIdx * kPeriod120Ns;
            scheduler.observeHardwareVsync(choreoNs, actualNs, kPeriod120Ns);
            if (i >= 60) {
                assert(std::llabs((actualNs - desiredNs) - kPeriod120Ns / 2) <= 100'000);
            }
        }
    }

    // Unexpected compositor drops in non-ahead modes count as misses and raise delay when room exists.
    {
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        for (int i = 0; i < static_cast<int>(PresentScheduler::kSettlingPresents) + 10; i++) {
            const int64_t vsyncNs = (i + 1) * kPeriodNs;
            scheduler.onMissed(false, 0, vsyncNs, scheduler.delayVsyncs(), kPeriodNs, false);
        }
        assert(scheduler.delayVsyncs() > 1);
        assert(scheduler.missedTotal() >= PresentScheduler::kSettlingPresents + 10);
    }
    // ANB-13: presenting ahead must be disabled when neither display timing nor an active
    // shared presentable swapchain backs it, so FIFO/Mailbox fallback uses 3 images instead of 6.
    assert(PresentScheduler::shouldPresentAhead(true, false, false, true));
    assert(PresentScheduler::shouldPresentAhead(false, true, true, true));
    assert(!PresentScheduler::shouldPresentAhead(false, true, false, true));
    assert(!PresentScheduler::shouldPresentAhead(true, true, true, false));
    assert(PresentScheduler::maxDelayFor(3, 3, 2, 34, false) == 2);

    // A confirmed refresh-rate transition resets hardware phase lock and re-enters settling so
    // pre-change phase or misses never corrupt the new display mode's timing.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kPeriod60Ns = 16'666'667;
        PresentScheduler scheduler;
        scheduler.setAppVsyncOffsetNs(0);
        scheduler.observeHardwareVsync(1'000'000'000, 1'000'000'000 - 3'000'000, kPeriod120Ns);
        assert(scheduler.hardwareVsyncNs(1'000'000'000, kPeriod120Ns) == 1'000'000'000 - 3'000'000);
        scheduler.onRefreshRateChanged();
        // Unlocked after refresh switch: falls back to appVsyncOffsetNs (0) until fresh feedback.
        assert(scheduler.hardwareVsyncNs(2'000'000'000, kPeriod60Ns) == 2'000'000'000);
        // Misses during settling after refresh switch must not raise delay.
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        const int before = scheduler.delayVsyncs();
        for (int i = 0; i < 10; i++) {
            scheduler.onDropped(2'000'000'000 + i * kPeriod60Ns, before, kPeriod60Ns);
        }
        assert(scheduler.delayVsyncs() == before);
    }

    // Pre-switch miss history must be cleared on refresh-rate change: 3 misses at 120 Hz followed
    // by a switch to 60 Hz, 60 clean settling presents, and 1 miss at 60 Hz must keep delay == 1.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kPeriod60Ns = 16'666'667;
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        // Drain initial settling at 120 Hz with clean presents.
        int64_t t = 1'000'000'000;
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + kPeriod120Ns, t + kPeriod120Ns, 0);
        }
        // Accumulate 3 misses (one shy of kRaiseMisses = 4).
        for (int i = 0; i < 3; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + 2 * kPeriod120Ns, t + 2 * kPeriod120Ns, 0);
        }
        assert(scheduler.delayVsyncs() == 1);
        // Confirmed switch to 60 Hz clears miss history and re-enters settling.
        scheduler.onRefreshRateChanged();
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod60Ns;
            scheduler.onPresented(t, 1, kPeriod60Ns, t + kPeriod60Ns, t + kPeriod60Ns, 0);
        }
        // One single miss at 60 Hz must NOT combine with the 3 old 120 Hz misses to raise delay.
        t += kPeriod60Ns;
        scheduler.onPresented(t, 1, kPeriod60Ns, t + 2 * kPeriod60Ns, t + 2 * kPeriod60Ns, 0);
        assert(scheduler.delayVsyncs() == 1);
    }

    // Integration regression through FramePacer::setVsyncPeriod(..., authoritative):
    // A fractional 120.00 -> 119.88 Hz OS refresh-rate callback must be accepted by FramePacer,
    // reset PresentScheduler miss history and hardware phase lock, while a non-authoritative
    // timing estimate keeps the 2% hysteresis gate.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kPeriod11988Ns = 8'341'675;
        FramePacer pacer(PacingMode::Smoothness, 60, kPeriod120Ns, JitterBuffer::Balanced);
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        scheduler.setAppVsyncOffsetNs(0);
        // Noisy non-authoritative estimate stays gated by 2% hysteresis.
        assert(!pacer.setVsyncPeriod(kPeriod11988Ns, false));
        assert(pacer.vsyncPeriodNs() == kPeriod120Ns);
        // Settle at 120 Hz, lock a hardware phase offset, and record 3 misses.
        int64_t t = 1'000'000'000;
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + kPeriod120Ns, t + kPeriod120Ns, 0);
        }
        scheduler.observeHardwareVsync(t, t - 2'500'000, kPeriod120Ns);
        assert(scheduler.hardwareVsyncNs(t, kPeriod120Ns) == t - 2'500'000);
        for (int i = 0; i < 3; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + 2 * kPeriod120Ns, t + 2 * kPeriod120Ns, 0);
        }
        assert(scheduler.delayVsyncs() == 1);
        // Authoritative OS callback to 119.88 Hz triggers the reset gate just like applyVsyncPeriod.
        assert(pacer.setVsyncPeriod(kPeriod11988Ns, true));
        assert(pacer.vsyncPeriodNs() == kPeriod11988Ns);
        scheduler.onRefreshRateChanged();
        // Repeated identical authoritative callback must not spuriously reset again.
        assert(!pacer.setVsyncPeriod(kPeriod11988Ns, true));
        // Hardware phase offset cleared until fresh 119.88 Hz feedback arrives.
        assert(scheduler.hardwareVsyncNs(t + kPeriod11988Ns, kPeriod11988Ns) == t + kPeriod11988Ns);
        // 60 clean presents + 1 miss at 119.88 Hz must keep delay == 1 (old 3 misses cleared).
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod11988Ns;
            scheduler.onPresented(t, 1, kPeriod11988Ns, t + kPeriod11988Ns, t + kPeriod11988Ns, 0);
        }
        t += kPeriod11988Ns;
        scheduler.onPresented(t, 1, kPeriod11988Ns, t + 2 * kPeriod11988Ns, t + 2 * kPeriod11988Ns, 0);
        assert(scheduler.delayVsyncs() == 1);
    }

    // Delayed authoritative callback after continuous least-squares estimator has already
    // converged within 500 ns of the new 119.88 Hz mode (8,341,169 vs 8,341,666 ns): comparing
    // against the previous authoritative mode (8,333,333 ns) must still return true and reset
    // scheduler miss history and hardware phase lock.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kFitted11988Ns = 8'341'169;
        constexpr int64_t kAuthoritative11988Ns = 8'341'666;
        FramePacer pacer(PacingMode::Smoothness, 60, kPeriod120Ns, JitterBuffer::Balanced);
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        scheduler.setAppVsyncOffsetNs(0);
        int64_t t = 1'000'000'000;
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + kPeriod120Ns, t + kPeriod120Ns, 0);
        }
        scheduler.observeHardwareVsync(t, t - 2'500'000, kPeriod120Ns);
        for (int i = 0; i < 3; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + 2 * kPeriod120Ns, t + 2 * kPeriod120Ns, 0);
        }
        // Let the continuous estimator converge to 8,341,169 ns (497 ns from authoritative 119.88 Hz)
        // BEFORE Android delivers the delayed refresh-rate callback.
        for (int v = 0; v < 80; v++) {
            t += kFitted11988Ns;
            pacer.onVsync(t, nullptr, 0);
        }
        assert(std::llabs(pacer.vsyncPeriodNs() - kAuthoritative11988Ns) <= 500);
        // Delayed authoritative callback must still recognize the genuine mode switch from 120 Hz.
        assert(pacer.setVsyncPeriod(kAuthoritative11988Ns, true));
        assert(pacer.vsyncPeriodNs() == kAuthoritative11988Ns);
        scheduler.onRefreshRateChanged();
        assert(scheduler.hardwareVsyncNs(t + kAuthoritative11988Ns, kAuthoritative11988Ns) ==
               t + kAuthoritative11988Ns);
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kAuthoritative11988Ns;
            scheduler.onPresented(t, 1, kAuthoritative11988Ns, t + kAuthoritative11988Ns,
                                  t + kAuthoritative11988Ns, 0);
        }
        t += kAuthoritative11988Ns;
        scheduler.onPresented(t, 1, kAuthoritative11988Ns, t + 2 * kAuthoritative11988Ns,
                              t + 2 * kAuthoritative11988Ns, 0);
        assert(scheduler.delayVsyncs() == 1);
    }

    // Inferred non-authoritative 60 -> 120 Hz transition must retain 120 Hz as the fixed baseline
    // so a subsequent delayed authoritative 119.88 Hz callback still resets scheduler history even
    // after the continuous estimator converges within 500 ns.
    {
        constexpr int64_t kPeriod60Ns = 16'666'667;
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kFitted11988Ns = 8'341'169;
        constexpr int64_t kAuthoritative11988Ns = 8'341'666;
        FramePacer pacer(PacingMode::Smoothness, 60, kPeriod60Ns, JitterBuffer::Balanced);
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        scheduler.setAppVsyncOffsetNs(0);
        // Non-authoritative inferred 60 -> 120 Hz switch.
        assert(pacer.setVsyncPeriod(kPeriod120Ns, false));
        scheduler.onRefreshRateChanged();
        int64_t t = 1'000'000'000;
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + kPeriod120Ns, t + kPeriod120Ns, 0);
        }
        scheduler.observeHardwareVsync(t, t - 2'500'000, kPeriod120Ns);
        for (int i = 0; i < 3; i++) {
            t += kPeriod120Ns;
            scheduler.onPresented(t, 1, kPeriod120Ns, t + 2 * kPeriod120Ns, t + 2 * kPeriod120Ns, 0);
        }
        for (int v = 0; v < 80; v++) {
            t += kFitted11988Ns;
            pacer.onVsync(t, nullptr, 0);
        }
        assert(std::llabs(pacer.vsyncPeriodNs() - kAuthoritative11988Ns) <= 500);
        // Delayed authoritative 119.88 Hz callback must compare against retained 120 Hz baseline.
        assert(pacer.setVsyncPeriod(kAuthoritative11988Ns, true));
        scheduler.onRefreshRateChanged();
        assert(scheduler.hardwareVsyncNs(t + kAuthoritative11988Ns, kAuthoritative11988Ns) ==
               t + kAuthoritative11988Ns);
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kAuthoritative11988Ns;
            scheduler.onPresented(t, 1, kAuthoritative11988Ns, t + kAuthoritative11988Ns,
                                  t + kAuthoritative11988Ns, 0);
        }
        t += kAuthoritative11988Ns;
        scheduler.onPresented(t, 1, kAuthoritative11988Ns, t + 2 * kAuthoritative11988Ns,
                              t + 2 * kAuthoritative11988Ns, 0);
        assert(scheduler.delayVsyncs() == 1);
    }

    // Real callback sequence: infer 60 -> 120, learn hardware phase, then fit 119.88
    // before Android confirms it. The scheduler must see two changes and forget the offset.
    for (int amplitude : {0, 25'000, 50'000, 75'000, 100'000, 150'000}) {
        constexpr int64_t fast = 8'333'333;
        constexpr int64_t fractional = 8'341'666;
        FramePacer pacer(PacingMode::Smoothness, 60, kPeriodNs, JitterBuffer::Balanced);
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        scheduler.setAppVsyncOffsetNs(0);
        int generation = 0;
        auto tick = [&](int64_t t) {
            if (pacer.trackVsync(t)) {
                generation++;
                scheduler.onRefreshRateChanged(pacer.vsyncPeriodNs());
            }
        };
        int64_t t = 0;
        for (int i = -240; i <= 240; i++) {
            const int jitter = i <= 0 ? 0 : (i % 2 ? amplitude : -amplitude);
            t = 10'000'000'000LL + i * (i <= 0 ? kPeriodNs : fast) + jitter;
            tick(t);
        }
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += fast;
            tick(t);
            scheduler.onPresented(t, 1, fast, t + fast, t + fast, 0);
        }
        scheduler.observeHardwareVsync(t, t - 2'500'000, fast);
        assert(scheduler.hardwareVsyncNs(t, fast) != t);
        for (int i = 0; i < 600; i++) {
            t += fractional;
            tick(t);
        }
        assert(generation == 1);
        assert(std::llabs(pacer.vsyncPeriodNs() - fractional) <= 500);
        assert(pacer.setVsyncPeriod(fractional, true));
        generation++;
        scheduler.onRefreshRateChanged(fractional);
        assert(generation == 2 && scheduler.hardwareVsyncNs(t, fractional) == t);
        assert(!pacer.setVsyncPeriod(fractional, true));
    }

    // Refresh transition after an adaptive delay lowering with an elevated guard (e.g. 60 Hz
    // lowered delay 2 -> 1 with a 10 ms guard, then switching to 144 Hz = 6.944 ms period):
    // onRefreshRateChanged(newPeriodNs) must undo the lowering and reset the adaptive guard into
    // the new window so 144 Hz presents continue qualifying for onPresented(), while preserving
    // explicit user overrides (setGuardNs / setDelay).
    {
        constexpr int64_t kPeriod60Ns = 16'666'667;
        constexpr int64_t kPeriod144Ns = 6'944'444;
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        scheduler.setAheadWindowNs(kPeriod60Ns);
        int64_t t = 1'000'000'000;
        // Drain settling at 60 Hz, then raise delay 1 -> 2.
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) {
            t += kPeriod60Ns;
            scheduler.onPresented(t, 1, kPeriod60Ns, t + kPeriod60Ns, t + kPeriod60Ns, 0);
        }
        for (int i = 0; i < 4; i++) {
            t += kPeriod60Ns;
            scheduler.onPresented(t, 1, kPeriod60Ns, t + 2 * kPeriod60Ns, t + 2 * kPeriod60Ns, 0);
        }
        assert(scheduler.delayVsyncs() == 2);
        // Feed ahead outcomes at 60 Hz whose frames need 9.5 ms (earliestVsyncs == 1, slack == 12 ms,
        // margin == 2.5 ms -> needNs = 9.5 ms -> guard = 10 ms) over > 5 s so scheduler lowers
        // delay 2 -> 1 with an elevated 10 ms guard.
        for (int i = 0; i < 360; i++) {
            t += kPeriod60Ns;
            const int64_t target = t + 2 * kPeriod60Ns;
            scheduler.onAheadOutcome(12'000'000, t, 2, true, target, target - kPeriod60Ns,
                                     2'500'000, kPeriod60Ns);
        }
        assert(scheduler.delayVsyncs() == 1);
        assert(scheduler.guardNs() == 10'000'000);
        // Switch to 144 Hz (6.944 ms window < 10 ms old guard).
        scheduler.onRefreshRateChanged(kPeriod144Ns);
        scheduler.setAheadWindowNs(kPeriod144Ns);
        assert(scheduler.delayVsyncs() == 2);
        assert(scheduler.guardNs() == PresentScheduler::kInitialGuardNs);
        assert(scheduler.guardNs() < kPeriod144Ns - PresentScheduler::kLowerGuardHeadroomNs);
        // 144 Hz presents with ~4 ms slack now qualify under the renderer's `slack >= guardNs` gate
        // and cleanly finish settling + adapt.
        int qualified = 0;
        for (int i = 0; i < 100; i++) {
            t += kPeriod144Ns;
            const int64_t slackNs = 4'000'000;
            if (slackNs >= scheduler.guardNs()) {
                qualified++;
                scheduler.onPresented(t, scheduler.delayVsyncs(), kPeriod144Ns,
                                      t + scheduler.delayVsyncs() * kPeriod144Ns,
                                      t + scheduler.delayVsyncs() * kPeriod144Ns, 0, slackNs);
            }
        }
        assert(qualified == 100);

        // Explicit user overrides (`fix(delay, guard)`) must survive onRefreshRateChanged().
        PresentScheduler fixed;
        fixed.fix(2, 4'000'000);
        fixed.onRefreshRateChanged(kPeriod144Ns);
        assert(fixed.delayVsyncs() == 2);
        assert(fixed.guardNs() == 4'000'000);
    }

    // Refresh transition after ahead-presented lowering when Frame Warp later disables ahead
    // presentation: onRefreshRateChanged() must clear `aheadSeen_` so subsequent ordinary
    // presents can still lower delay back to 1 instead of staying stuck at 2 indefinitely.
    {
        constexpr int64_t kPeriod120Ns = 8'333'333;
        constexpr int64_t kPeriod60Ns = 16'666'667;
        PresentScheduler scheduler;
        scheduler.setMaxDelay(PresentScheduler::kMaxDelay);
        scheduler.setAheadWindowNs(kPeriod120Ns);
        int64_t t = 1'000'000'000;
        auto ahead = [&](bool missed) {
            const int delay = scheduler.delayVsyncs();
            t += kPeriod120Ns;
            const int64_t actual = t + (delay + (missed ? 1 : 0)) * kPeriod120Ns;
            const int64_t earliest = missed ? actual : t + kPeriod120Ns;
            scheduler.onAheadOutcome(5'000'000, t, delay, true, actual, earliest, 2'500'000,
                                     kPeriod120Ns);
            scheduler.onPresented(t, delay, kPeriod120Ns, actual, earliest, 2'500'000, 5'000'000);
        };
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) ahead(false);
        for (int i = 0; i < 4; i++) ahead(true);
        assert(scheduler.delayVsyncs() == 2);
        for (int i = 0; i < 720; i++) ahead(false);
        assert(scheduler.delayVsyncs() == 1);
        scheduler.onRefreshRateChanged(kPeriod60Ns);
        scheduler.setAheadWindowNs(kPeriod60Ns);
        assert(scheduler.delayVsyncs() == 2);
        // Only ordinary presents (no ahead outcomes) after switch -> must lower back to 1.
        for (uint32_t i = 0;
             i < PresentScheduler::kSettlingPresents + 2 * PresentScheduler::kLowerWindow; i++) {
            t += kPeriod60Ns;
            const int delay = scheduler.delayVsyncs();
            scheduler.onPresented(t, delay, kPeriod60Ns, t + delay * kPeriod60Ns, t + kPeriod60Ns,
                                  0);
        }
        assert(scheduler.delayVsyncs() == 1);

        // Delayed Frame Warp lock: after 120 -> 60 Hz switch, 61 clean ahead presents restore
        // `aheadSeen_` before Frame Warp locks and switches to ordinary presents; ordinary
        // presents (`slackNs < 0`) must clear `aheadSeen_` and still lower delay back to 1.
        PresentScheduler delayedWarp;
        delayedWarp.setMaxDelay(PresentScheduler::kMaxDelay);
        delayedWarp.setAheadWindowNs(kPeriod120Ns);
        int64_t t2 = 1'000'000'000;
        auto ahead2 = [&](bool missed) {
            const int delay = delayedWarp.delayVsyncs();
            t2 += kPeriod120Ns;
            const int64_t actual = t2 + (delay + (missed ? 1 : 0)) * kPeriod120Ns;
            const int64_t earliest = missed ? actual : t2 + kPeriod120Ns;
            delayedWarp.onAheadOutcome(5'000'000, t2, delay, true, actual, earliest, 2'500'000,
                                       kPeriod120Ns);
            delayedWarp.onPresented(t2, delay, kPeriod120Ns, actual, earliest, 2'500'000,
                                    5'000'000);
        };
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents; i++) ahead2(false);
        for (int i = 0; i < 4; i++) ahead2(true);
        assert(delayedWarp.delayVsyncs() == 2);
        for (int i = 0; i < 720; i++) ahead2(false);
        assert(delayedWarp.delayVsyncs() == 1);
        delayedWarp.onRefreshRateChanged(kPeriod60Ns);
        delayedWarp.setAheadWindowNs(kPeriod60Ns);
        assert(delayedWarp.delayVsyncs() == 2);
        for (uint32_t i = 0; i < PresentScheduler::kSettlingPresents + 1; i++) {
            t2 += kPeriod60Ns;
            const int d = delayedWarp.delayVsyncs();
            delayedWarp.onAheadOutcome(5'000'000, t2, d, true, t2 + d * kPeriod60Ns,
                                       t2 + kPeriod60Ns, 2'500'000, kPeriod60Ns);
            delayedWarp.onPresented(t2, d, kPeriod60Ns, t2 + d * kPeriod60Ns, t2 + kPeriod60Ns,
                                    2'500'000, 5'000'000);
        }
        for (uint32_t i = 0;
             i < PresentScheduler::kSettlingPresents + 2 * PresentScheduler::kLowerWindow; i++) {
            t2 += kPeriod60Ns;
            const int delay = delayedWarp.delayVsyncs();
            delayedWarp.onPresented(t2, delay, kPeriod60Ns, t2 + delay * kPeriod60Ns,
                                    t2 + kPeriod60Ns, 0);
        }
        assert(delayedWarp.delayVsyncs() == 1);
    }

    return 0;
}
