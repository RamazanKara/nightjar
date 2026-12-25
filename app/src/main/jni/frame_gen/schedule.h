// Frame generation for the native renderers (docs/designs/42-frame-generation.md): when a refresh
// between two real pictures is filled and how far the newest one is moved on for it, when the work
// costs too much, and which search is used. Free of Vulkan and OpenGL ES types for the host tests
// (app/src/test/native/frame_gen_schedule_test.cpp). One thread at a time.
#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <numeric>
#include <vector>

#include "../frame_gen_api.h"

namespace framegen {

// Pictures further apart than this are not two of one motion: the stream paused.
constexpr int64_t kLongestPeriodNs = 100'000'000;
// With no new picture for this many periods the predicted one gives way to the real one it was
// made from: a view that stopped must end where it is.
constexpr int64_t kSettlePeriods = 3;
// What a predicted picture's draw takes at most, from its start to the GPU being done.
constexpr int64_t kDrawNs = 3'000'000;
// A step smaller than this many picture periods is not worth a draw.
constexpr float kSmallestStep = 0.02f;

// The last few of something counted in nanoseconds.
template <size_t N>
class LastTimes {
public:
    void add(int64_t ns) { times_[count_++ % N] = ns; }
    void clear() { count_ = 0; }
    size_t size() const { return std::min(count_, N); }
    bool full() const { return count_ >= N; }
    // The one that `place` others are smaller than (or equal to and before)
    int64_t sorted(size_t place) const {
        for (size_t i = 0; i < size(); i++) {
            size_t before = 0;
            for (size_t j = 0; j < size(); j++) {
                before += times_[j] < times_[i] || (times_[j] == times_[i] && j < i) ? 1 : 0;
            }
            if (before == place) return times_[i];
        }
        return 0;
    }

private:
    std::array<int64_t, N> times_ {};
    size_t count_ = 0;
};

// The refreshes between two real pictures. A picture's `shown` is the vsync the pacer chose for it.
// Shown on arrival, as in low latency, nothing says beforehand which refresh is free: there is no
// frame generation then.
//
// A game slower than the stream has the PC send its last picture again. Such a repeat changes
// nothing about where the view is: the picture held is the last one that showed something new, and
// it goes on moving over its repeats (the design's "Games slower than the stream").
class FillSchedule {
public:
    explicit FillSchedule(const FrameGenApi* api)
        : api_(api), repeats_(api ? api->repeats_new() : nullptr, Free {api}) {}

    // Whether the picture about to be drawn for the first time, of `bytes` encoded ones (0: not
    // known), is taken for the one held again: its first draw is moved on like any other of that.
    bool expectsAgain(uint32_t bytes) const {
        return held_.number != 0 && api_->repeats_expects(repeats_.get(), bytes) != 0;
    }

    // Real picture `number` was drawn for the first time, `again` as expectsAgain() said.
    void onPicture(int64_t number, int64_t hostPtsNs, int64_t shownNs, uint32_t bytes, bool again) {
        const int64_t apart = hostPtsNs - last_.ptsNs;
        if (last_.number != 0 && apart > 0 && apart <= kLongestPeriodNs) {
            periods_.add(apart);
            if (periods_.full()) steadyNs_ = typicalPeriodNs();
        } else {
            periods_.clear();
        }
        last_ = {number, hostPtsNs, shownNs};
        again = again && held_.number != 0;
        api_->repeats_came(repeats_.get(), static_cast<uint32_t>(number), bytes, again ? 1 : 0);
        if (!again) hold();
        drawn_ = 0.0f;
    }

    // What the comparison with the picture held said about picture `number`: it shows something
    // new, or the PC sent the same `again`.
    void told(int64_t number, bool again) {
        api_->repeats_told(repeats_.get(), static_cast<uint32_t>(number), again ? 1 : 0);
        if (number != last_.number) return;
        const bool takenForNew = held_.number == number;
        if (again && takenForNew && before_.number != 0) {
            held_ = before_;
            before_ = {};
            if (!spacings_.empty()) spacings_.pop_back();
        } else if (!again && !takenForNew) {
            hold();
        }
    }

    void restart() { *this = FillSchedule(api_); }

    // The refresh the last real picture is for, a repeat or not.
    int64_t shownNs() const { return last_.shownNs; }

    // The picture whose motion the draws are moved on by, 0 before there is one.
    int64_t held() const { return held_.number; }

    // Whether the game is slower than the stream.
    bool repeats() const { return repeats_ && api_->repeats_any(repeats_.get()) != 0; }

    // The usual time between two pictures of the stream, 0 before there is one.
    int64_t typicalPeriodNs() const { return periods_.sorted(periods_.size() / 2); }

    // Whether the screen has refreshes to fill at the rate pictures come.
    bool worthIt(int64_t refreshNs) const {
        const int64_t typical = typicalPeriodNs();
        return typical > 0 && refreshNs > 0 &&
               api_->worth_it(1e9f / static_cast<float>(typical), 1e9f / static_cast<float>(refreshNs)) != 0;
    }

    // What a picture's search, check and draws are measured against. They run once a picture of the
    // stream, so a screen of more hertz does not leave them less time: half the time to the next
    // picture, or a refresh where that is longer. 0 until enough pictures came to know their rate:
    // the first of a stream are often further apart, and would allow a search too much.
    int64_t searchTimeNs(int64_t refreshNs) const { return steadyNs_ == 0 ? 0 : std::max(refreshNs, steadyNs_ / 2); }

    // How far the picture held is moved on in any draw of it for the refresh at `shownNs`.
    float phaseAt(int64_t shownNs) const {
        const int64_t since = shownNs - held_.shownNs;
        if (held_.periodNs == 0 || since <= 0 || since > kSettlePeriods * held_.periodNs) return 0.0f;
        // One repeat more than the game had lately: the view stopped
        if (api_->repeats_go_on(repeats_.get()) == 0) return 0.0f;
        return api_->phase(since, held_.periodNs);
    }

    // Whether that refresh, which has no real picture of its own, gets a draw.
    bool fills(int64_t shownNs, int64_t refreshNs) const {
        // Not in place of the picture itself
        if (shownNs < last_.shownNs + refreshNs / 2) return false;
        const float phase = phaseAt(shownNs);
        if (std::fabs(phase - drawn_) < kSmallestStep) return false;
        // Back to the real picture, at whatever rate
        return phase == 0.0f || worthIt(refreshNs);
    }

    // The picture on screen was drawn this far on.
    void onDrawn(float phase) { drawn_ = phase; }

    // A later refresh may still get a draw, so the vsync callbacks go on.
    bool pending(int64_t shownNs) const {
        return drawn_ != 0.0f || (held_.periodNs != 0 && shownNs - held_.shownNs <= kSettlePeriods * held_.periodNs);
    }

private:
    struct Free {
        const FrameGenApi* api;
        void operator()(FrameGenRepeats* repeats) const { api->repeats_free(repeats); }
    };
    struct Last {
        int64_t number = 0, ptsNs = 0, shownNs = 0;
    };
    // The newest picture that showed something new. `periodNs`: the game's time between it and the
    // one before; 0 when they are not two of one motion.
    struct Held {
        int64_t number = 0, ptsNs = 0, shownNs = 0, periodNs = 0;
    };
    // New pictures whose distance is remembered, for a game slower than the stream
    static constexpr size_t kSpacings = 4;

    // The last picture is a new one.
    void hold() {
        const int64_t spacing = last_.ptsNs - held_.ptsNs;
        int64_t period = 0;
        if (held_.number != 0 && spacing > 0 && spacing <= kLongestPeriodNs) {
            // One more than counts, for a picture that turns out to be a repeat
            if (spacings_.size() > kSpacings) spacings_.erase(spacings_.begin());
            spacings_.push_back(spacing);
            period = gamePeriodNs(spacing);
        } else {
            spacings_.clear();
        }
        before_ = held_;
        held_ = {last_.number, last_.ptsNs, last_.shownNs, period};
    }

    // The game's time between the last two new pictures, `spacing` apart in the stream. With a game
    // slower than the stream that is a whole number of the stream's pictures: 40 fps in 60 are 17
    // and 33 ms in turns, never 25. Where the last few differ by no more than one picture, their
    // mean is nearer the truth. A game that is uneven itself is taken at its word.
    int64_t gamePeriodNs(int64_t spacing) const {
        if (!repeats()) return spacing;
        const auto from = spacings_.end() - static_cast<ptrdiff_t>(std::min(spacings_.size(), kSpacings));
        const auto [least, most] = std::minmax_element(from, spacings_.end());
        if (*most - *least > typicalPeriodNs() * 5 / 4) return spacing;
        return std::accumulate(from, spacings_.end(), int64_t(0)) / (spacings_.end() - from);
    }

    const FrameGenApi* api_;
    std::unique_ptr<FrameGenRepeats, Free> repeats_;
    Last last_;
    Held held_;
    Held before_;  // the one held before, while the held one may still turn out to show the same
    std::vector<int64_t> spacings_;
    LastTimes<5> periods_;
    int64_t steadyNs_ = 0;  // the usual one of five
    float drawn_ = 0.0f;
};

// The ticks between two of the GPU's time stamps, whose counter may have wrapped. Around a render pass
// it now and then has the second a little before the first: no time at all, not nearly a whole round.
inline uint64_t ticksBetween(uint64_t from, uint64_t to, uint64_t mask) {
    const uint64_t ticks = (to - from) & mask;
    return ticks > mask / 2 ? 0 : ticks;
}

// Notices when the search, the check and the draws take more of their time than there is beside the
// real picture's own draw, for several seconds on end. The self-test's limit is a lower one: it
// times neither the draws nor the clock a stream leaves the GPU at.
class CostGuard {
public:
    static constexpr int64_t kPatienceNs = 4'000'000'000;
    // Left to the real picture, or half of it, as on the desktop
    static constexpr int64_t kRealDrawNs = 2'500'000;

    // The GPU time one picture's work took, and FillSchedule::searchTimeNs(); true when it has been
    // too much for too long.
    bool tooMuch(int64_t nowNs, int64_t costNs, int64_t timeNs) {
        average_ = average_ == 0 ? costNs : average_ + (costNs - average_) / 8;
        if (timeNs <= 0 || average_ <= timeNs - std::min(timeNs / 2, kRealDrawNs)) {
            overSinceNs_ = 0;
            return false;
        }
        if (overSinceNs_ == 0) overSinceNs_ = nowNs;
        return nowNs - overSinceNs_ >= kPatienceNs;
    }

    int64_t averageNs() const { return average_; }

private:
    int64_t average_ = 0;
    int64_t overSinceNs_ = 0;
};

}  // namespace framegen
