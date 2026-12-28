#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <limits>

// Host timestamps supply frame cadence; local monotonic timestamps supply display
// deadlines. The renderer serializes every call. No Vulkan or Android dependency.
class PyroWavePresentTiming {
public:
    // HostTimes is Real VRR, for a display that refreshes when a frame comes: each frame is
    // shown at the time the shared present clock gives it (setHostSchedule), on no vsync grid.
    enum class Mode { Immediate = 0, Balanced = 1, CapFps = 2, Smoothness = 3, HostTimes = 4 };
    struct Plan {
        int64_t submitNs = 0;
        int64_t desiredPresentNs = 0;
        int64_t targetNs = 0;
        bool paced = false;
        int64_t idealNs = 0;  // Unrounded host mapping: when the picture was wanted.
    };

    // HostTimes: when to show the frame stamped `rtp` (the host's 90 kHz RTP timestamp) that
    // was ready at `readyUs`, in microseconds on readyUs's clock. The renderer answers from
    // the shared present clock (protocol/core/src/present_clock.rs), tests from a fake.
    using HostSchedule = uint64_t (*)(void *context, uint32_t rtp, uint64_t readyUs);

    void configure(Mode mode, int64_t nominalPeriodNs) {
        mode_ = mode;
        if (validPeriod(nominalPeriodNs)) periodNs_ = nominalPeriodNs;
        reset();
    }

    // Without a schedule, HostTimes shows frames as they arrive. reset() forgets this class's
    // own state only: the caller resets the clock behind the schedule alongside it.
    void setHostSchedule(HostSchedule schedule, void *context) {
        hostSchedule_ = schedule;
        hostContext_ = context;
        clearTimeline();
    }

    // The stream's frame interval: on a screen at 2 to 4 times the stream's rate Smoothest video
    // and Balanced with FPS limit keep a stream frame of jitter in hand (cushionNs). Unknown (0)
    // keeps a refresh.
    void setStreamInterval(int64_t streamIntervalNs) {
        streamIntervalNs_ = validPeriod(streamIntervalNs) ? streamIntervalNs : 0;
    }

    // Whether a pacing has use for a layer of the renderer's own (direct_screen.h). Balanced gives each
    // picture its refresh there, Ultra low latency (atOnce) shows each at once. Low latency keeps to the
    // window: of two devices one was 3 ms faster with the layer at the screen's rate, the other 1 ms slower
    // there and 7 to 9 ms slower at half of it.
    static constexpr bool usesLayer(Mode mode, bool atOnce) {
        return mode == Mode::Balanced || (mode == Mode::Immediate && atOnce);
    }

    // Balanced: gives each picture a refresh and keeps to it (planHeld()), instead of the learned lead.
    void holdRefreshes(bool hold) {
        if (hold == hold_) return;
        hold_ = hold;
        clearTimeline();
    }

    // Balanced while the window's queue shows the pictures though the layer could: they go there as they
    // come, as with Immediate, and the queue keeps them even (layerBetter()). Without it Balanced paces them.
    void queuePlainly(bool plain) { plainQueue_ = plain; }

    // A stream/swapchain change invalidates the host mapping and old feedback.
    // Keep the selected mode and measured display period.
    void reset() {
        clearTimeline();
        phaseNs_ = 0;
        feedbackPhaseNs_ = 0;
        leadNs_ = std::min(kInitialLeadNs, maximumLeadNs());
        clearLearning();
        clearHeld();
        arrivals_ = 0;
    }

    // Use the display's measured cycle, independently of the stream's FPS.
    void setRefreshPeriod(int64_t measuredPeriodNs) {
        if (!validPeriod(measuredPeriodNs)) return;
        const int64_t difference = measuredPeriodNs > periodNs_
                ? measuredPeriodNs - periodNs_ : periodNs_ - measuredPeriodNs;
        const bool changed = difference > periodNs_ / 20;
        periodNs_ = measuredPeriodNs;
        leadNs_ = std::min(leadNs_, maximumLeadNs());
        if (changed) {
            clearTimeline();
            clearLearning();
            clearHeld();
            phaseNs_ = 0;
            feedbackPhaseNs_ = 0;
        }
    }

    // Choreographer's source timestamp, not callback arrival time. Its measured
    // interval is supplied separately by setRefreshPeriod(). Skip delayed/duplicate
    // samples, and prefer actual presentation feedback while it is fresh.
    void observeVsync(int64_t frameTimeNs) {
        if (!validTime(frameTimeNs) || frameTimeNs <= phaseNs_) return;
        if (feedbackPhaseNs_ != 0 && frameTimeNs >= feedbackPhaseNs_ &&
            frameTimeNs - feedbackPhaseNs_ < kPhaseFreshNs) return;
        phaseNs_ = frameTimeNs;
    }

    // readyNs must remain the frame's original local completion timestamp. Plans
    // are cached by host timestamp: waiting/polling the same frame cannot move its
    // deadline or accumulate another frame of latency. Local ptsUs is NOT an input.
    Plan plan(int64_t hostPresentationTimeUs, int64_t readyNs) {
        // Also while the window shows them, for layerBetter()
        if (mode_ == Mode::Balanced && hostPresentationTimeUs > 0 && validTime(readyNs)) {
            learnNetwork(hostPresentationTimeUs, readyNs);
            if (hold_ && phaseNs_ != 0) return planHeld(hostPresentationTimeUs, readyNs);
        }
        if (mode_ == Mode::Immediate || (mode_ == Mode::Balanced && plainQueue_) ||
            hostPresentationTimeUs <= 0 || !validTime(readyNs) ||
            (mode_ == Mode::HostTimes && hostSchedule_ == nullptr)) {
            clearTimeline();
            return {readyNs, 0, 0, false};
        }
        if (anchored_ && hostPresentationTimeUs == lastHostUs_) return lastPlan_;
        if (mode_ == Mode::HostTimes) return planHostTimes(hostPresentationTimeUs, readyNs);

        bool restart = !anchored_ || hostPresentationTimeUs < lastHostUs_ || readyNs < lastReadyNs_;
        if (!restart) {
            restart = readyNs - lastReadyNs_ > pauseGapNs() ||
                      hostPresentationTimeUs - lastHostUs_ > pauseGapNs() / 1000;
        }
        if (restart) anchor(hostPresentationTimeUs, readyNs);

        // Bound clock discontinuities before converting microseconds to ns.
        int64_t elapsedUs = hostPresentationTimeUs - anchorHostUs_;
        if (elapsedUs < 0 || elapsedUs > kAnchorSpanNs / 1000) {
            anchor(hostPresentationTimeUs, readyNs);
            elapsedUs = 0;
        }
        int64_t idealNs = anchorLocalNs_ + elapsedUs * 1000;
        const int64_t earliestNs = readyNs + leadNs_;
        if (idealNs < readyNs - periodNs_ * 2 || idealNs > readyNs + maximumAheadNs()) {
            anchor(hostPresentationTimeUs, readyNs);
            idealNs = anchorLocalNs_;
        }
        recoverEarlyTimeline(readyNs, idealNs);
        const int64_t targetNs = nextVsync(std::max(idealNs, earliestNs));
        lastPlan_ = {std::max(readyNs, targetNs - leadNs_),
                     phaseNs_ == 0 ? targetNs : targetNs - periodNs_ / 2,
                     targetNs, true, idealNs};
        lastHostUs_ = hostPresentationTimeUs;
        lastReadyNs_ = readyNs;

        // Preserve the unrounded host timeline when rebasing, never the last
        // display deadline. Non-integer refresh ratios must not drift a vsync/frame.
        if (elapsedUs > kRebaseNs / 1000) {
            anchorHostUs_ = hostPresentationTimeUs;
            anchorLocalNs_ = idealNs;
        }
        return lastPlan_;
    }

    // Call only after a successful present, with the timestamp immediately before
    // its queue submission. The fixed-size ring also bounds missing driver reports.
    void recordPresent(uint32_t id, const Plan &planned, int64_t submittedNs) {
        if (id == 0 || !planned.paced || !validTime(submittedNs)) return;
        for (auto &entry : pending_) if (entry.id == id) entry.id = 0;
        pending_[nextPending_] = {id, submittedNs, planned.targetNs, settling_ != 0};
        nextPending_ = (nextPending_ + 1) % pending_.size();
        if (settling_ != 0) --settling_;
    }

    // VK_GOOGLE_display_timing times are local monotonic ns. The earliest time
    // less the compositor margin describes the latest successful ready deadline;
    // subtracting our submission time estimates the lead this frame needed.
    void feedback(uint32_t id, int64_t actualNs, int64_t earliestNs, int64_t marginNs) {
        Entry entry;
        bool found = false;
        for (auto &pending : pending_) {
            if (pending.id == id && id != 0) {
                entry = pending;
                pending.id = 0;
                found = true;
                break;
            }
        }
        if (!found || !validTime(actualNs) || actualNs < entry.submittedNs ||
            actualNs - entry.submittedNs > kFeedbackAgeNs) return;
        observeShown(entry.targetNs, actualNs);
        // A zero margin supplies no positive slack evidence; keep the phase but
        // do not mistake an unreported margin for a whole refresh of GPU work.
        if (entry.settling || earliestNs < entry.submittedNs || earliestNs > actualNs ||
            marginNs <= 0 || marginNs > earliestNs - entry.submittedNs) return;
        const int64_t neededNs = earliestNs - entry.submittedNs - marginNs;
        if (neededNs > maximumLeadNs()) return;
        needs_[nextNeed_] = std::max(kMinLeadNs, neededNs);
        nextNeed_ = (nextNeed_ + 1) % needs_.size();
        needCount_ = std::min(needCount_ + 1, needs_.size());
        if (needCount_ < kMinimumSamples) return;

        auto sorted = needs_;
        std::sort(sorted.begin(), sorted.begin() + needCount_);
        // A bounded recent percentile rejects isolated stalls; sustained changes
        // raise the lead quickly. Reductions are deliberately slower to avoid hunts.
        const int64_t wanted = std::min(maximumLeadNs(),
                sorted[(needCount_ - 1) * 9 / 10] + kSafetyNs);
        if (wanted > leadNs_) {
            leadNs_ = wanted;
            lowerCount_ = 0;
        } else if (++lowerCount_ >= kLowerSamples) {
            leadNs_ = std::max(wanted, leadNs_ - kLowerStepNs);
            lowerCount_ = 0;
        }
    }

    // When the display showed a picture, from any source, and the refresh it was planned for (0
    // without a plan).
    void observeShown(int64_t targetNs, int64_t actualNs) {
        if (!validTime(actualNs)) return;
        if (actualNs > feedbackPhaseNs_) {
            feedbackPhaseNs_ = actualNs;
            phaseNs_ = actualNs;
        }
        if (!hold_ || targetNs <= 0) return;
        if (actualNs - targetNs > periodNs_ / 2) ++heldLate_;
        if (++heldCount_ < kHeldWindow) return;
        // Pictures that keep missing their refresh: this display's compositor or GPU needs longer. Once
        // they make it for a while less is tried again, more rarely each time that was too little.
        if (heldLate_ * 8 >= heldCount_) {
            heldMoreNs_ = std::min(heldMoreNs_ + periodNs_ / 4, periodNs_);
            if (heldTried_) heldPatience_ = std::min(heldPatience_ * 2, kHeldMostPatience);
            heldTried_ = false;
            heldCalm_ = 0;
        } else if ((heldMoreNs_ > 0 || heldTried_) && heldLate_ * 32 <= heldCount_ && ++heldCalm_ >= heldPatience_) {
            // At 0 the last try was enough, and a later miss is a new matter
            heldTried_ = heldMoreNs_ > 0;
            heldMoreNs_ = std::max<int64_t>(heldMoreNs_ - periodNs_ / 4, 0);
            heldCalm_ = 0;
        }
        heldCount_ = heldLate_ = 0;
    }
    bool phaseMeasured() const { return feedbackPhaseNs_ != 0; }

    int64_t leadNs() const { return hold_ ? heldLeadNs() : leadNs_; }
    // planHeld(): how much longer than they need pictures are kept for the network's sake
    int64_t networkHoldNs() const { return networkHoldNs_; }
    // Balanced: whether planHeld() on the layer is better than the window's queue. With a picture for every refresh
    // the queue, once full, stays full, three refreshes deep at 120 Hz. On a network that pauses often that
    // costs no more than the layer has to hold and shows them more evenly; on a calm one the layer is 4 to
    // 8 ms faster and about as even. At 60 Hz the queue is a refresh shorter and never the slower one.
    // With a stream a little slower the queue runs empty by itself and is the faster one, at 90 pictures on
    // 120 refreshes by 7 ms and about as even. From two refreshes a picture on the layer is ahead again.
    bool layerBetter() const {
        if (streamIntervalNs_ <= periodNs_ + periodNs_ / 200) return periodNs_ < kShortQueueNs && networkEven_;
        return screenMuchFaster();
    }
    int64_t periodNs() const { return periodNs_; }
    int64_t phaseNs() const { return phaseNs_; }
    // When the last picture planned was wanted, before the display's refreshes; 0 before there is one.
    int64_t idealNs() const { return lastPlan_.idealNs; }
    size_t pendingCount() const {
        size_t count = 0;
        for (const auto &entry : pending_) if (entry.id != 0) ++count;
        return count;
    }

private:
    static constexpr int64_t kInitialLeadNs = 2'000'000;
    static constexpr int64_t kMinLeadNs = 500'000;
    static constexpr int64_t kSafetyNs = 500'000;
    static constexpr int64_t kLowerStepNs = 250'000;
    static constexpr int64_t kPhaseFreshNs = 500'000'000;
    static constexpr int64_t kFeedbackAgeNs = 250'000'000;
    static constexpr int64_t kAnchorSpanNs = 2'000'000'000;
    static constexpr int64_t kRebaseNs = 1'000'000'000;
    static constexpr size_t kMinimumSamples = 8;
    static constexpr unsigned kLowerSamples = 16;
    static constexpr unsigned kEarlySamples = 8;
    // The shared clock holds a ready frame 50 ms at most (present_clock.rs, max_hold_us). An
    // answer further out than twice that cannot be a schedule; bounding it also keeps the
    // conversion back to nanoseconds from overflowing whatever the schedule answers.
    static constexpr int64_t kHostHoldLimitNs = 100'000'000;
    // planHeld(): the draw's part of the lead; how much later than the lead's time a picture may be for
    // its refresh; how much earlier beyond two refreshes; and how long all must have been a refresh too
    // early before they are shown one sooner.
    static constexpr int64_t kHeldDrawNs = 4'200'000;
    static constexpr int64_t kHeldLateNs = 1'500'000;
    static constexpr int64_t kHeldEarlyNs = 2'000'000;
    static constexpr int64_t kHeldSurplusNs = 300'000'000;
    static constexpr unsigned kHeldWindow = 64;
    // In windows: about 9 s at 120 fps, and up to 5 minutes
    static constexpr unsigned kHeldPatience = 16;
    static constexpr unsigned kHeldMostPatience = 512;
    // learnNetwork(): over how many pictures, how many before the first answer, how often it is asked,
    // how many in 100 may come later than the hold covers, and how many calmer answers in a row lower it
    static constexpr size_t kNetworkPictures = 1024;
    static constexpr size_t kNetworkFirst = 256;
    static constexpr size_t kNetworkEvery = 64;
    static constexpr size_t kNetworkLatePercent = 3;
    static constexpr unsigned kNetworkCalm = 4;
    // layerBetter(): how many answers in a row must say that the network is calm (all but a few pictures
    // within two refreshes), about 9 s at 120 fps after the last pauses are forgotten; and the refresh from which the window's queue is a short one
    static constexpr unsigned kNetworkEven = 16;
    static constexpr int64_t kShortQueueNs = 12'000'000;
    static constexpr int64_t kNetworkJumpNs = 1'000'000'000;
    static constexpr int64_t kNetworkHostLimitUs = 1'000'000'000'000'000;
    struct Entry {
        uint32_t id = 0;
        int64_t submittedNs = 0;
        int64_t targetNs = 0;
        bool settling = false;
    };

    static bool validPeriod(int64_t value) { return value >= 1'000'000 && value <= 100'000'000; }
    static bool validTime(int64_t value) {
        return value > 0 && value < std::numeric_limits<int64_t>::max() - 4'000'000'000;
    }
    int64_t maximumLeadNs() const { return std::min<int64_t>(periodNs_ * 2, 50'000'000); }
    int64_t pauseGapNs() const { return std::max<int64_t>(100'000'000, periodNs_ * 3); }
    int64_t maximumAheadNs() const { return std::max<int64_t>({periodNs_ * 4, cushionNs() * 4, 50'000'000}); }
    // Smoothest video and Balanced with FPS limit plan each frame a refresh past the lead, and on a
    // screen at 2 to 4 times the stream's rate the refreshes a frame stays there, a stream frame: a
    // frame up to that late still makes its refresh, as on a screen at the stream's rate, where a
    // refresh is a frame. One refresh would keep only half a frame at 60 fps on 120 Hz. At any other
    // rate a stream frame adds more delay than it buys (25 ms more at 24 fps on 60 Hz), and a
    // 10 fps stream would wait 100 ms. Balanced keeps none.
    int64_t cushionNs() const {
        if (mode_ != Mode::Smoothness && mode_ != Mode::CapFps) return 0;
        return periodNs_ * heldRefreshes();
    }
    // FramePacingPolicy.refreshesPerFrame's rule: the multiple the refresh is of the stream's rate,
    // 2 to 4 to within half a hertz per multiple, else 1 (also without a stream interval)
    int heldRefreshes() const {
        if (streamIntervalNs_ <= 0) return 1;
        const double refreshHz = 1e9 / double(periodNs_);
        const double fps = 1e9 / double(streamIntervalNs_);
        for (int k = 2; k <= 4; ++k) {
            if (std::fabs(refreshHz - fps * k) <= 0.5 * k) return k;
        }
        return 1;
    }
    int64_t nextVsync(int64_t timeNs) const {
        if (phaseNs_ == 0) return timeNs;
        const int64_t delta = timeNs - phaseNs_;
        int64_t remainder = delta % periodNs_;
        if (remainder < 0) remainder += periodNs_;
        return remainder == 0 ? timeNs : timeNs + periodNs_ - remainder;
    }
    // Exactly 1.5 refreshes a picture (80 on 120, 60 on 90) is not, however the two rates are rounded
    bool screenMuchFaster() const { return streamIntervalNs_ > periodNs_ * 3 / 2 + periodNs_ / 200; }
    // From ready to shown: the compositor starts a refresh ahead, and the draw comes before that
    int64_t heldLeadNs() const { return periodNs_ + std::min(periodNs_ / 2, kHeldDrawNs) + heldMoreNs_; }
    // Each picture gets the refresh as far after the last picture's as the PC's times are apart, and
    // keeps it although it was ready somewhat earlier or later: shown evenly, without a delay added
    // up over the stream. One too late for its refresh, or ready more than two too early, takes the
    // first it can have, and the next ones follow from there. Once all have been a refresh too early
    // for a while (kHeldSurplusNs), they move one back: that picture replaces the last, and giving the
    // delay back right after a pause of the network would cost one more with every pause. This also takes
    // up the difference between the PC's clock and the display's.
    // None is for an earlier refresh than the last one's: the compositor takes them in turn, so it
    // shows at that one instead of the last.
    //
    // On a network that brings pictures unevenly a first refresh is chosen later by networkHoldNs_, so
    // the late ones still make theirs. The pictures wait at the compositor, up to two refreshes ahead:
    // here the next ones ready, all at once after a pause, would take the place of one still waiting.
    Plan planHeld(int64_t hostUs, int64_t readyNs) {
        if (anchored_ && hostUs == lastHostUs_) return lastPlan_;
        const int64_t leadNs = heldLeadNs();
        int64_t targetNs = nextVsync(readyNs + leadNs + networkHoldNs_);
        if (anchored_ && hostUs > lastHostUs_ && hostUs - lastHostUs_ < pauseGapNs() / 1000 &&
            readyNs >= lastReadyNs_ && readyNs - lastReadyNs_ < pauseGapNs()) {
            const int64_t refreshes =
                    std::max<int64_t>(1, ((hostUs - lastHostUs_) * 1000 + periodNs_ / 2) / periodNs_);
            // From half a refresh before, so the measured phase may have moved a little since
            const int64_t keptNs = nextVsync(lastPlan_.targetNs + refreshes * periodNs_ - periodNs_ / 2);
            const int64_t earlyNs = keptNs - readyNs - leadNs;
            if (earlyNs >= -kHeldLateNs && earlyNs <= periodNs_ * 2 + kHeldEarlyNs + networkHoldNs_) {
                targetNs = keptNs;
                if (earlyNs < periodNs_ + networkHoldNs_) {
                    surplusSinceNs_ = 0;
                } else if (surplusSinceNs_ == 0) {
                    surplusSinceNs_ = readyNs;
                } else if (readyNs - surplusSinceNs_ >= kHeldSurplusNs) {
                    targetNs -= periodNs_;
                    surplusSinceNs_ = 0;
                }
            } else {
                surplusSinceNs_ = 0;
            }
        }
        if (anchored_) targetNs = std::max(targetNs, nextVsync(lastPlan_.targetNs - periodNs_ / 2));
        anchored_ = true;
        lastHostUs_ = hostUs;
        lastReadyNs_ = readyNs;
        lastPlan_ = {std::max(readyNs, targetNs - leadNs - kHeldLateNs - periodNs_ * 2), targetNs - periodNs_ / 2, targetNs,
                     true, targetNs};
        return lastPlan_;
    }
    // How late the network brings pictures: against the PC's times, from the earliest of the last
    // kNetworkPictures. What all but a few of them were late by, less the part of a refresh that is
    // spare anyway, is held in quarters of a refresh, three at most: 0 on a calm network, so nothing is
    // waited for there. More at once, less only after a while, so the hold does not go up and down.
    void learnNetwork(int64_t hostUs, int64_t readyNs) {
        if (hostUs > kNetworkHostLimitUs || hostUs == learnedUs_) return;
        learnedUs_ = hostUs;
        const int64_t late = readyNs - hostUs * 1000;
        // The PC's times start anew, or a long stall: what was seen before says nothing about now
        if (arrivals_ != 0 && std::abs(late - arrivedLate_[(arrivals_ - 1) % kNetworkPictures]) > kNetworkJumpNs) {
            arrivals_ = 0;
        }
        arrivedLate_[arrivals_ % kNetworkPictures] = late;
        ++arrivals_;
        if (arrivals_ < kNetworkFirst || arrivals_ % kNetworkEvery != 0) return;
        const size_t count = std::min(arrivals_, kNetworkPictures);
        auto sorted = arrivedLate_;
        const auto usual = sorted.begin() + count * (100 - kNetworkLatePercent) / 100;
        std::nth_element(sorted.begin(), usual, sorted.begin() + count);
        const int64_t earliest = *std::min_element(sorted.begin(), usual + 1);
        const int64_t spreadNs = *usual - earliest;
        if (spreadNs > periodNs_ * 2) {
            evenAnswers_ = 0;
            if (spreadNs > periodNs_ * 5 / 2) networkEven_ = false;
        } else if (++evenAnswers_ >= kNetworkEven || arrivals_ == kNetworkFirst) {
            networkEven_ = true;
        }
        const int64_t quarterNs = periodNs_ / 4;
        const int64_t wantedNs = quarterNs * std::clamp<int64_t>((spreadNs - 1) / quarterNs, 0, 3);
        if (wantedNs >= networkHoldNs_) {
            networkHoldNs_ = wantedNs;
            networkCalm_ = 0;
        } else if (++networkCalm_ >= kNetworkCalm) {
            networkHoldNs_ = std::max(networkHoldNs_ - quarterNs, wantedNs);
            networkCalm_ = 0;
        }
    }
    // Real VRR: the display refreshes when the frame comes, so the frame asks for the clock's
    // time itself and there is no vsync to round to. It is handed over the learned compositor
    // lead before that time, as in the grid modes, and never before it is ready. The clock
    // keeps its own timeline (pauses, restarts, the delay); this only caches the answer, so
    // asking again for the same frame neither moves its time nor counts it twice.
    Plan planHostTimes(int64_t hostUs, int64_t readyNs) {
        // presentationTimeUs = floor(rtp * 1000 / 90), so the RTP timestamp is its ceiling back
        // (android_present_clock.c). Unsigned on purpose: a host time that cannot be right
        // wraps to some timestamp, which the clock handles like any jump of the video clock.
        const uint32_t rtp = uint32_t((uint64_t(hostUs) * 9 + 99) / 100);
        const uint64_t readyUs = uint64_t(readyNs) / 1000;
        const uint64_t presentUs = hostSchedule_(hostContext_, rtp, readyUs);
        const uint64_t holdUs = presentUs > readyUs ?
                std::min<uint64_t>(presentUs - readyUs, uint64_t(kHostHoldLimitNs / 1000)) : 0;
        // Keep the ready time's sub-microsecond part so a frame that is on time is not shown
        // early.
        const int64_t presentNs = holdUs == 0 ? readyNs : int64_t(readyUs + holdUs) * 1000;
        lastPlan_ = {std::max(readyNs, presentNs - leadNs_), presentNs, presentNs, true, presentNs};
        anchored_ = true;
        lastHostUs_ = hostUs;
        lastReadyNs_ = readyNs;
        return lastPlan_;
    }
    // Delivery may improve after the host-to-local offset was established.
    // Tolerate one period of jitter beyond the lead and selected mode's cushion.
    // Eight consecutive early frames distinguish sustained improvement from a
    // short burst. Remove only the smallest excess common to that run.
    void recoverEarlyTimeline(int64_t readyNs, int64_t &idealNs) {
        const int64_t excessNs = idealNs - readyNs - leadNs_ - cushionNs();
        if (excessNs <= periodNs_) {
            earlyCount_ = 0;
            minimumEarlyNs_ = 0;
            return;
        }
        minimumEarlyNs_ = earlyCount_ == 0 ? excessNs : std::min(minimumEarlyNs_, excessNs);
        if (++earlyCount_ < kEarlySamples) return;
        anchorLocalNs_ -= minimumEarlyNs_;
        idealNs -= minimumEarlyNs_;
        earlyCount_ = 0;
        minimumEarlyNs_ = 0;
    }

    void clearTimeline() {
        earlyCount_ = 0;
        minimumEarlyNs_ = 0;
        anchored_ = false;
        lastHostUs_ = lastReadyNs_ = 0;
        lastPlan_ = {};
        pending_ = {};
        nextPending_ = 0;
        settling_ = 3;
        surplusSinceNs_ = 0;
    }
    void clearLearning() {
        needs_ = {};
        nextNeed_ = needCount_ = 0;
        lowerCount_ = 0;
    }
    void clearHeld() {
        heldMoreNs_ = 0;
        heldCount_ = heldLate_ = heldCalm_ = 0;
        heldPatience_ = kHeldPatience;
        heldTried_ = false;
        networkHoldNs_ = 0;
        networkCalm_ = 0;
        networkEven_ = false;
        evenAnswers_ = 0;
    }
    void anchor(int64_t hostUs, int64_t readyNs) {
        clearTimeline();
        clearLearning();
        anchored_ = true;
        anchorHostUs_ = hostUs;
        anchorLocalNs_ = readyNs + leadNs_ + cushionNs();
    }

    Mode mode_ = Mode::Immediate;
    HostSchedule hostSchedule_ = nullptr;
    void *hostContext_ = nullptr;
    int64_t periodNs_ = 16'666'667;
    int64_t streamIntervalNs_ = 0;
    int64_t leadNs_ = kInitialLeadNs;
    int64_t phaseNs_ = 0;
    int64_t feedbackPhaseNs_ = 0;
    bool hold_ = false;
    bool plainQueue_ = false;
    int64_t heldMoreNs_ = 0;
    unsigned heldCount_ = 0;
    unsigned heldLate_ = 0;
    unsigned heldCalm_ = 0;
    unsigned heldPatience_ = kHeldPatience;
    bool heldTried_ = false;
    int64_t surplusSinceNs_ = 0;
    std::array<int64_t, kNetworkPictures> arrivedLate_{};
    size_t arrivals_ = 0;
    int64_t networkHoldNs_ = 0;
    unsigned networkCalm_ = 0;
    int64_t learnedUs_ = 0;
    bool networkEven_ = false;
    unsigned evenAnswers_ = 0;
    bool anchored_ = false;
    int64_t anchorHostUs_ = 0;
    int64_t anchorLocalNs_ = 0;
    int64_t lastHostUs_ = 0;
    int64_t lastReadyNs_ = 0;
    Plan lastPlan_{};
    std::array<Entry, 64> pending_{};
    size_t nextPending_ = 0;
    unsigned settling_ = 3;
    std::array<int64_t, 32> needs_{};
    size_t nextNeed_ = 0;
    size_t needCount_ = 0;
    unsigned lowerCount_ = 0;
    unsigned earlyCount_ = 0;
    int64_t minimumEarlyNs_ = 0;
};
