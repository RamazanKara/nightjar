#pragma once
// Moonlight-X (see SOURCE), modified 2026-12-21 for RamazanKara/Rubylight to track stable vsync runs.

// 2026-12-29 RamazanKara/Rubylight: fixed storage for slot timing history.
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <vector>

// Decides which decoded frame to show at each display vsync.
//
// This file has no Android dependencies so the pacing logic can be tested on its own.

namespace vkr {

// Matches PreferenceConfiguration.FRAME_PACING_*
enum class PacingMode : int {
    MinLatency = 0,
    Balanced = 1,
    CapFps = 2,
    Smoothness = 3,
    HostTimed = 4,
};

struct FrameTiming {
    int64_t hostPtsNs = 0;   // Host present time, in the stream's timestamp epoch
    int64_t arrivalNs = 0;   // Local CLOCK_MONOTONIC time the decoded frame became available
    int64_t targetNs = 0;    // HostTimed: local time the frame is due, before any phase shift
};

// How much delay the host timeline adds to ride out variation in frame transit times.
// Matches PreferenceConfiguration.JITTER_BUFFER_*.
enum class JitterBuffer : int {
    LowLatency = 0,
    Balanced = 1,
    Smooth = 2,
    LowestLatency = 3,  // Less buffer than LowLatency, which like it only evens out the host's
                        // timing when frames span more than one vsync
    Instant = 4,        // No buffer: each frame goes to the next vsync it can make, keeping
                        // to one frame per slot (frameVsyncNs()), and a newer frame for the
                        // same vsync replaces it. The host timeline goes on learning as for
                        // LowestLatency, for switching back.
};

// Maps host frame timestamps onto the local clock.
//
// Sunshine captures each frame as soon as the host desktop presents it and stamps it with
// that present time, so the spacing of host timestamps is the host display's real cadence.
// The time from a frame's host timestamp to its arrival here (transit) is then only encode,
// network and decode delay, and its variation is the jitter we have to buffer for. Showing a
// frame at hostPts + offset, where offset covers nearly all observed transit times, recreates
// the host's cadence with a constant delay.
// Incremental O(log N) sliding-window order statistic backed by two flat heaps with lazy
// deletion and an O(1) global value shift. Zero per-frame heap allocations after warm-up.
class SlidingQuantile {
public:
    void clear() {
        low_.clear();
        high_.clear();
        side_.clear();
        lowLive_ = 0;
        highLive_ = 0;
        minActiveId_ = 0;
        nextId_ = 0;
        valueShift_ = 0;
    }

    void shift(int64_t deltaNs) { valueShift_ += deltaNs; }

    size_t size() const { return lowLive_ + highLive_; }

    void push(int64_t value) {
        const int64_t stored = value - valueShift_;
        const uint64_t id = nextId_++;
        pruneHigh();
        if (highLive_ > 0 && stored >= high_.front().val) {
            high_.push_back({stored, id});
            std::push_heap(high_.begin(), high_.end(), MinCmp{});
            highLive_++;
            side_.push_back(1);
        }
        else {
            low_.push_back({stored, id});
            std::push_heap(low_.begin(), low_.end(), MaxCmp{});
            lowLive_++;
            side_.push_back(0);
        }
    }

    void popOldest() {
        if (side_.empty()) return;
        if (side_.front()) {
            highLive_--;
        }
        else {
            lowLive_--;
        }
        side_.pop_front();
        minActiveId_++;
        maybeCompact();
    }

    // Returns the k-th smallest live element (0-indexed), bit-exact with std::nth_element.
    int64_t kth(size_t k) {
        const size_t targetLow = k + 1;
        while (lowLive_ > targetLow) {
            pruneLow();
            const Item item = low_.front();
            std::pop_heap(low_.begin(), low_.end(), MaxCmp{});
            low_.pop_back();
            lowLive_--;
            side_[static_cast<size_t>(item.id - minActiveId_)] = 1;
            high_.push_back(item);
            std::push_heap(high_.begin(), high_.end(), MinCmp{});
            highLive_++;
        }
        while (lowLive_ < targetLow) {
            pruneHigh();
            const Item item = high_.front();
            std::pop_heap(high_.begin(), high_.end(), MinCmp{});
            high_.pop_back();
            highLive_--;
            side_[static_cast<size_t>(item.id - minActiveId_)] = 0;
            low_.push_back(item);
            std::push_heap(low_.begin(), low_.end(), MaxCmp{});
            lowLive_++;
        }
        pruneLow();
        return low_.front().val + valueShift_;
    }

private:
    struct Item {
        int64_t val;
        uint64_t id;
    };
    struct MaxCmp {
        bool operator()(const Item& a, const Item& b) const { return a.val < b.val; }
    };
    struct MinCmp {
        bool operator()(const Item& a, const Item& b) const { return a.val > b.val; }
    };

    void pruneLow() {
        while (!low_.empty() && low_.front().id < minActiveId_) {
            std::pop_heap(low_.begin(), low_.end(), MaxCmp{});
            low_.pop_back();
        }
    }

    void pruneHigh() {
        while (!high_.empty() && high_.front().id < minActiveId_) {
            std::pop_heap(high_.begin(), high_.end(), MinCmp{});
            high_.pop_back();
        }
    }

    void maybeCompact() {
        const size_t live = lowLive_ + highLive_;
        if (low_.size() + high_.size() <= live * 4 + 256) return;
        auto keep = [this](const Item& item) { return item.id < minActiveId_; };
        low_.erase(std::remove_if(low_.begin(), low_.end(), keep), low_.end());
        high_.erase(std::remove_if(high_.begin(), high_.end(), keep), high_.end());
        std::make_heap(low_.begin(), low_.end(), MaxCmp{});
        std::make_heap(high_.begin(), high_.end(), MinCmp{});
    }

    std::vector<Item> low_;
    std::vector<Item> high_;
    std::deque<uint8_t> side_;
    size_t lowLive_ = 0;
    size_t highLive_ = 0;
    uint64_t minActiveId_ = 0;
    uint64_t nextId_ = 0;
    int64_t valueShift_ = 0;
};

class HostTimeline {
public:
    explicit HostTimeline(JitterBuffer jitterBuffer);

    void reset();

    // Checks a frame's host timestamp against the last one. Returns false if it broke the
    // timeline (the stream restarted or timestamps jumped) and the estimate was reset.
    bool checkContinuity(int64_t hostPtsNs);

    // Records a decoded frame, measured against the host time it's scheduled from (its host
    // timestamp, or its place on the line the pacer fits to them)
    void addSample(int64_t scheduledPtsNs, int64_t arrivalNs);

    // Starts the window over, keeping the delay, for when what samples are measured against
    // changes. Against the fitted line, the window is at least minWindowNs long.
    void restartWindow(int64_t minWindowNs, int64_t minDecayDivisor);

    // Moves the offset and every transit time in the window by deltaNs, for when what samples
    // are measured against moves by -deltaNs, so the scheduled times stay where they were
    void shift(int64_t deltaNs);

    bool hasEstimate() const { return started_; }

    // Past the warm-up at the start of the stream (kWarmupNs), which runs with no buffer
    bool warmedUp() const { return warmedUp_; }

    // Local time minus host time that frames are scheduled at
    int64_t offsetNs() const { return offsetNs_; }

    // Smallest transit time currently in the window
    int64_t minTransitNs() const;

    // How long the scheduled time is after the smallest transit time
    int64_t bufferNs() const { return hasEstimate() ? offsetNs_ - minTransitNs() : 0; }

    JitterBuffer jitterBuffer() const { return jitterBuffer_; }

    // Switches to another preset mid-stream. The transit times seen so far and the current
    // offset are kept, so the buffer moves to the new preset's as it normally adapts.
    void setJitterBuffer(JitterBuffer jitterBuffer);

    // How many vsyncs each frame stays on screen (FramePacer::updateSlot()). With more than one,
    // LowLatency covers less of the transit times (see the presets in frame_pacer.cpp).
    void setSlotVsyncs(int64_t slotVsyncs);

    // Largest buffer to keep (FramePacer::bufferCapNs())
    void setMaxBufferNs(int64_t maxBufferNs) { maxBufferNs_ = maxBufferNs; }

    // The start of a stream, when its first frames arrive late (the first keyframe is large):
    // no buffer then, and those frames don't count toward the buffer after it (see addSample())
    static constexpr int64_t kWarmupNs = 1'000'000'000;

private:
    // Sets the preset's window, coverage and decay, keeping what restartWindow() and
    // setSlotVsyncs() asked for
    void applyPreset();

    JitterBuffer jitterBuffer_;

    // Window of transit samples the offset is taken from
    int64_t windowNs_;
    int64_t baseWindowNs_ = 0;
    int64_t baseDecayDivisor_ = 0;
    // The least window and decay divisor restartWindow() last asked for
    int64_t minWindowNs_ = 0;
    int64_t minDecayDivisor_ = 0;
    int64_t slotVsyncs_ = 1;

    // The offset covers this fraction of transit times. The rest arrive after their
    // scheduled time and are shown at the first vsync after they arrive.
    double coverage_;
    double baseCoverage_;

    // When transit times come down, the offset follows by this fraction of the difference
    // per frame
    int64_t decayDivisor_;

    int64_t maxBufferNs_ = 0;
    int64_t startNs_ = 0;
    bool warmedUp_ = false;

    struct Sample {
        int64_t arrivalNs;
        int64_t transitNs;
    };

    std::deque<Sample> window_;
    std::deque<Sample> minQueue_;  // Increasing transit times, for the window minimum
    SlidingQuantile quantile_;
    int64_t offsetNs_ = 0;
    int64_t lastPtsNs_ = 0;
    bool started_ = false;
};

class FramePacer {
public:
    // Upper bound on maxQueued() in any mode
    static constexpr size_t kMaxQueuedFrames = 6;

    FramePacer(PacingMode mode, int streamFps, int64_t vsyncPeriodNs, JitterBuffer jitterBuffer);

    PacingMode mode() const { return mode_; }

    bool setVsyncPeriod(int64_t periodNs, bool authoritative = false);
    void setStreamFrameRateMilliHz(int fpsMilliHz);
    int64_t vsyncPeriodNs() const { return periodNs_; }
    // The last accepted display mode period (authoritative OS callback or corroborated transition).
    int64_t modePeriodNs() const { return authoritativePeriodNs_ > 0 ? authoritativePeriodNs_ : periodNs_; }

    // Detects a corroborated display refresh-rate change (> 2% from modeBaseNs) across a full
    // settled 60-interval vsync window, normalizing clean integer-multiple missed callbacks
    // (k in 1..4) without letting alternating/asymmetric jitter or mixed transition windows
    // bias the estimate. Returns the corroborated period in ns, or 0 if not corroborated.
    static int64_t detectCorroboratedPeriod(const std::deque<int64_t>& deltas, int64_t modeBaseNs);

    // Most frames that may wait to be shown. The caller drops the oldest beyond this.
    size_t maxQueued() const;

    // Called for each decoded frame as it arrives. Fills in frame.targetNs.
    void onFrameArrived(FrameTiming& frame);

    // The renderer updates the scheduler between these two steps. A true return is exactly
    // one inferred mode change, independent of subsequent clock refinements.
    bool trackVsync(int64_t vsyncNs);
    int chooseFrame(const FrameTiming* frames, size_t count);

    // Called at each vsync with the waiting frames, oldest first. Returns the index of the
    // frame to show (the caller drops the ones before it), or -1 to keep the current one.
    int onVsync(int64_t vsyncNs, const FrameTiming* frames, size_t count);

    // The caller showed a frame outside onVsync (lowest latency mode presenting on arrival)
    void onPresentedImmediately(int64_t nowNs);

    // HostTimed: the vsync a waiting frame is due to be shown at, so the caller can present it
    // right away and ask for that vsync, rather than waiting for the vsync to come around.
    // Returns 0 if the frame can't be committed yet: frames are shown in the order they're
    // presented, so the vsync must be later than the last one a frame was committed to, and it
    // must be within presentAheadVsyncs() of the last vsync. Every frame presented ahead holds
    // a swapchain image until it's on screen; with too many, the render thread blocks waiting
    // for a free one, which makes it late for vsyncs and for frames arriving.
    int64_t plannedVsyncNs(const FrameTiming& frame) const { return frameVsyncNs(frame, true); }

    // How many vsyncs ahead frames may be committed: one, or with several vsyncs a frame, that
    // many, which still holds about one frame waiting at a time. A frame then has up to that
    // many vsyncs before its own to be presented in, which a longer present guard may need (on
    // an iPlay 70 mini Ultra, 6.3 ms of its 6.9 ms vsyncs at a delay of one vsync, streaming
    // 72 fps on 144 Hz).
    int64_t presentAheadVsyncs() const { return std::clamp<int64_t>(slotVsyncs_, 1, kMaxPresentAheadVsyncs); }
    static constexpr int64_t kMaxPresentAheadVsyncs = 4;

    // A frame was presented ahead of time for vsyncNs (from plannedVsyncNs())
    void onPresentedAhead(int64_t vsyncNs);

    // The caller presents frames ahead (plannedVsyncNs()), so onVsync() only gets frames that
    // couldn't be: late ones. It then shows the newest due frame and nothing early; its rules
    // for easing frames into place would take frames that are about to be presented ahead
    // with time to spare and present them with none.
    void setPresentAhead(bool presentAhead) { presentAhead_ = presentAhead; }

    // Switches the jitter buffer preset mid-stream. The presets lock to the host's cadence
    // differently (updatePhase()), so locking starts over, as when the cadence changes.
    void setJitterBuffer(JitterBuffer jitterBuffer);

    // VRR is chosen or the screen sets its own refresh (MediaCodecDecoderRenderer.vrrForHolds):
    // nothing is held for its turn there (heldVsyncs())
    void setAdaptiveRefresh(bool adaptive) { adaptiveRefresh_ = adaptive; }

    // With frames presented ahead, how long before its vsync a frame must be due for that vsync
    // (PresentScheduler::guardNs()). Frames due later go to the next vsync.
    void setPresentGuardNs(int64_t guardNs) { presentGuardNs_ = guardNs; }
    int64_t presentGuardNs() const { return presentAhead_ ? presentGuardNs_ : 0; }

    // The vsync count at a vsync time near the last one seen
    int64_t vsyncIndexAt(int64_t vsyncNs) const {
        return vsyncIndex_ + (vsyncNs - lastVsyncNs_ + (vsyncNs >= lastVsyncNs_ ? periodNs_ / 2 : -periodNs_ / 2)) / periodNs_;
    }

    // HostTimed: extra delay added to line frames up with the vsyncs they're shown at
    int64_t phaseShiftNs() const { return shiftNs_; }
    bool phaseLocked() const { return phaseLocked_; }
    // Vsyncs each frame is held for, from the spacing of host timestamps
    int64_t slotVsyncs() const { return slotVsyncs_; }
    int64_t slotParity() const { return slotParity_; }
    // Vsyncs counted so far, including ones whose callbacks were missed
    int64_t vsyncIndex() const { return vsyncIndex_; }
    const HostTimeline& timeline() const { return timeline_; }

    // Frames the pacer chose not to show
    uint64_t framesSkipped() const { return framesSkipped_; }

    // Frames still arriving when they should be ready are cut short then, where the decoder can
    // show what arrived (PyroWave), rather than shown late (LiSetPartialFrameDeadline()).
    //
    // How long a frame took from its last packet to being ready to show (decoded)
    void addReadyCost(int64_t costNs);

    // HostTimed: how long after a frame's host timestamp its last packet must be in for it to be
    // ready in time to be shown on schedule, judged from a frame that just arrived: the time it
    // must be ready by, less the 90th percentile of recent ready costs. False when frames aren't
    // scheduled by their timestamps, or before there are enough ready costs to go on.
    // readyByNs and readyCostNs, if given, get the time the frame must be ready by and the
    // percentile of ready costs, for the trace.
    bool partialDeadlineOffsetNs(const FrameTiming& frame, int64_t* offsetNs, int64_t* readyByNs = nullptr,
                                 int64_t* readyCostNs = nullptr) const;
    static constexpr int kPartialReadyPercentile = 90;
    static constexpr size_t kPartialReadySamples = 64;
    static constexpr size_t kPartialMinReadySamples = 16;

    // How far the host's frames drift against our vsyncs, in slots per frame
    double phaseDriftPerFrame() const { return driftPerFrame_; }

    // Delay added to frames' host timestamps beyond the transit buffer when locked: the time
    // after the fitted line they're scheduled at, plus the vsync alignment
    int64_t scheduleDelayNs() const { return shiftNs_ + static_cast<int64_t>(lateNs_); }

    // Most delay each preset's buffer may hold, so that no preset's delay reaches the one above
    // it: Lowest latency (and Instant, when switched back from) one slot, Low latency two, and
    // Balanced and Smooth what the queue holds (bufferCapNs()). With frames locked to a line,
    // Low and Lowest latency's delay after the line counts toward it too (updatePhase()).
    //
    // Without these, all of them shared the queue's three frames, and the bursts of late frames
    // after a network stall took every preset there: replaying PyroWave sessions at 120 and
    // 144 fps over Wi-Fi, Lowest latency sat at it 13-18% of the time and Low latency about as
    // often as Balanced (21%). Capped, Lowest latency's 99th percentile delay from arrival to
    // vsync came down from 27-29 ms to 14-20 ms and Low latency's from 27-31 ms to 20-26 ms,
    // for 10-40% more uneven frames in Lowest latency and 1-5% more in Low latency. Steady
    // HEVC sessions never reach the caps.
    static constexpr int64_t kLowestLatencyCapSlots = 1;
    static constexpr int64_t kLowLatencyCapSlots = 2;

    // Window the frame schedule is fitted over
    static constexpr int64_t kPhaseWindowNs = 16'000'000'000;
    // What's kept of it when the frames stop fitting a line: enough to see a 71.82 fps game's
    // timestamps step by a 143.64 Hz host refresh (every 2.8 s) before locking again
    static constexpr int64_t kRelockWindowNs = 4'000'000'000;
    // While locked, frames from before the last kRelockWindowNs are dropped when the whole
    // window packs looser than kTrimSpread slots around its line and those last seconds alone
    // pack tighter than kTightSpread (updatePhase())
    static constexpr double kTrimSpread = 0.25;
    static constexpr double kTightSpread = 0.1;

private:
    // plannedVsyncNs(), or with committable false, the vsync even if it's too far off to
    // commit the frame to yet
    int64_t frameVsyncNs(const FrameTiming& frame, bool committable) const;
    void advanceVsyncIndex(int64_t vsyncNs);
    void resolvePauses(int64_t periodNs, int64_t errorNs, bool settled);
    void verifyResumedClock(int64_t intervalNs, int64_t step);
    size_t vsyncsSinceFit_ = 0;  // vsyncs tracked since the period was last fitted
    void updateSlot(const FrameTiming& frame);
    struct PhaseFit {
        double interval = 0;  // The game's frame interval
        double low = 0;       // The earliest sample against the line
        double latest = 0;    // The latest sample against the line
        double spread = 0;    // From the earliest sample against it to the latest
    };
    static constexpr size_t kRefitEveryFrames = 8;
    bool fitPhase(size_t from, PhaseFit* out) const;
    void updatePhase(FrameTiming& frame);
    void scheduleFrom(FrameTiming& frame, int64_t measuredPtsNs, bool onLine, int64_t scheduledPtsNs);
    void resetPhase();
    int64_t slotPeriodNs() const { return slotVsyncs_ * periodNs_; }
    // The vsyncs each frame stays on a refresh 2 to 4 times the stream's rate (2 for 60 fps on
    // 120 Hz), else 1, by the rule of FramePacingPolicy.refreshesPerFrame (Java), which holds
    // MediaCodec's Smoothest and FPS-capped frames for their turn there too; 1 with adaptive refresh
    int heldVsyncs() const;
    static constexpr int kMaxHeldVsyncs = 4;
    // Where frames are held for their turn, frames that wait more than a vsync and kEarlySpareNs at it
    // for kEarlyForNs in a row move the turns a vsync earlier (onVsync()), as FramePacingPolicy's
    // EARLY_FOR_NS and EARLY_SPARE_NS (Java) move MediaCodec's
    static constexpr int64_t kEarlyForNs = 2'000'000'000;
    static constexpr int64_t kEarlySpareNs = 3'000'000;
    // Balanced on integer multiples (e.g. 60 fps on 120 Hz) drains sustained post-stall latency
    // via bounded hysteresis once frames wait >= period + 2 ms across kBalancedEarlyTrigger
    // frames without missing the previous refresh, staying clear of +/-1 ms jitter and
    // tolerating occasional sub-threshold arrivals that still wait > period.
    static constexpr int64_t kBalancedEarlySpareNs = 2'000'000;
    static constexpr int64_t kBalancedEarlyHoldNs = 1'000'000;
    static constexpr int kBalancedEarlyTrigger = 12;
    // The most delay the current preset's buffer may hold (kLowestLatencyCapSlots)
    int64_t bufferCapNs() const;

    PacingMode mode_;
    int64_t streamIntervalNs_;
    bool adaptiveRefresh_ = false;

    // The vsync period, measured from vsync times once there are enough of them. The phase
    // lock needs it exact: Android may report 144 Hz for a panel that runs at 143.64 Hz.
    int64_t periodNs_;
    // Fixed display-mode baseline (set on startup, authoritative OS callbacks, and accepted
    // inferred >2% transitions), kept separate from the continuously fitted `periodNs_` so a
    // delayed OS callback still triggers a refresh-mode reset after estimator convergence.
    int64_t authoritativePeriodNs_ = 0;
    struct VsyncSample {
        int64_t index;
        int64_t timeNs;
    };
    std::deque<VsyncSample> vsyncs_;
    std::deque<int64_t> recentVsyncDeltas_;
    int64_t deltaModeNs_ = 0;
    size_t consecutiveInMode_ = 0;
    // Confirmation uses the first mode, independent of the live clock fit.
    // Zero tolerance means the OS has already supplied the mode.
    int64_t inferredToleranceNs_ = 0;
    // Settled transition samples relative to the inference tick. Retain at
    // most two windows to compare complete cycles of timestamp jitter.
    std::vector<VsyncSample> inferredSamples_;
    VsyncSample inferredOrigin_{};
    int64_t previousCycle_ = 0;
    bool inferVsyncPeriod(int64_t periodNs);
    bool refineRepeatedPeriod(int64_t reportedPeriodNs);
    void refineInferredPeriod(int64_t periodNs, int64_t errorNs);
    void updateInferredPeriod(int64_t reportedPeriodNs = 0);

    int64_t lastVsyncNs_ = 0;
    int64_t vsyncIndex_ = 0;     // Vsyncs seen, counting ones whose callbacks we missed
    int64_t vsyncGridNs_ = 0;    // Phase-locked expected vsync time for stutter-proof index steps
    int64_t lastGapIndex_ = 0;   // First callback after a possible missed refresh
    // A resume timestamp stays fixed when an earlier pause is corrected.
    // Keep each projection until the resumed clock or the OS resolves it.
    struct Pause {
        int64_t resumeNs;
        int64_t durationNs;
        int64_t steps;  // Already counted, including any provisional correction
        bool onGrid;  // The pause spans whole ticks of the preceding clock
        int64_t adjustment = 0;
    };
    std::vector<Pause> pauses_;
    size_t resumedSamples_ = 0;
    int64_t lastPresentVsyncNs_ = 0;
    int64_t nextBalancedDueNs_ = 0;
    int balancedEarlyScore_ = 0;
    uint64_t framesSkipped_ = 0;
    // The vsync since which frames held for their turn came early for it (kEarlyForNs), 0 when not
    int64_t earlySinceNs_ = 0;

    // HostTimed
    HostTimeline timeline_;
    int64_t shiftNs_ = 0;
    bool phaseLocked_ = false;
    bool presentAhead_ = false;
    int64_t presentGuardNs_ = 0;
    double driftPerFrame_ = 0;
    double lateNs_ = 0;  // How far after the fitted line frames are scheduled
    double scheduledPtsNs_ = 0;  // Host time the last frame was scheduled at
    int64_t scheduledIndex_ = 0;
    bool transitOnLine_ = false;  // The timeline's samples are measured against the fitted line
    int64_t lockedSinceNs_ = 0;
    // Since when every frame could have been shown a vsync sooner (updatePhase()), or 0
    int64_t soonerSinceNs_ = 0;

    // Frames are shown every slotVsyncs_ vsyncs when the phase is locked, on the vsyncs whose
    // index is slotParity_ more than a multiple of slotVsyncs_
    int64_t slotVsyncs_ = 1;
    int64_t slotParity_ = 0;
    // Instant: consecutive frames that could have been shown a vsync before their slot
    int instantEarlyFrames_ = 0;
    static constexpr int kInstantEarlyFrames = 4;
    // Only the median and mean matter, so the oldest slot can be overwritten in place.
    static constexpr size_t kSlotDeltaWindow = 63;
    std::array<int64_t, kSlotDeltaWindow> ptsDeltas_{};
    size_t deltaCount_ = 0;
    size_t nextDelta_ = 0;
    int64_t lastPtsNs_ = 0;

    // Recent frames the schedule is fitted to, over kPhaseWindowNs
    struct PhaseSample {
        int64_t timeNs;
        int64_t frameIndex;  // Slots since the first sample, counting frames the host skipped
        int64_t hostPtsNs;
    };
    std::deque<PhaseSample> phaseSamples_;
    int64_t frameIndex_ = 0;
    PhaseFit cachedFit_;
    int64_t cachedFitAnchorIndex_ = 0;
    int64_t cachedFitAnchorPtsNs_ = 0;
    size_t phaseFramesSinceFit_ = 0;
    bool hasCachedFit_ = false;

    // Recent ready costs (addReadyCost())
    std::deque<int64_t> readyCosts_;

    // Scratch for the per-frame medians and percentiles, so the decode/present thread does not
    // allocate per frame; each is assigned into before use. Mutable for the const queries.
    mutable std::vector<double> spacingScratch_;
    mutable std::vector<int64_t> costScratch_;

public:
    size_t pendingPausesForTest() const { return pauses_.size(); }

    // Capacity of the scratch vectors, for the test that they stop growing after warm-up
    size_t scratchCapacityForTest() const {
        return spacingScratch_.capacity() + costScratch_.capacity();
    }
};

}  // namespace vkr
