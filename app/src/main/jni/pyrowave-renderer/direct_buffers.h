#pragma once

#include <algorithm>
#include <array>
#include <cstdint>
#include <deque>
#include <mutex>

// After detaching a layer, keep its Vulkan images until every draw into them is done.
// A window draw can reuse the same fence without using any of those images. Present thread only.
template <class Slots, class Poll>
bool pyroDirectDrawsDone(Slots &slots, Poll poll) {
    for (auto &slot : slots) {
        if (!slot.directDraw) continue;
        if (!poll(slot.drawFence)) return false;
        slot.directDraw = false;
    }
    return true;
}

// The buffers of the layer that pictures go to the display on without a swapchain (direct_screen.h),
// and what the display said about each picture. No Vulkan or Android dependency, so
// pyrowave_direct_buffers_test.cpp runs it with fences of its own.
//
// A buffer goes round: free, drawn into, the compositor's, and back with a fence that signals once
// the display has let go of it. The compositor returns it with the answer to the picture that came
// after it. A picture whose answer never comes keeps its buffer, and when none is left for
// STUCK_NS the layer is given up rather than the stream stopped.
//
// Fences: `int64_t signalNs(int fd)`, below 0 while it has not signalled, 0 when it did without a
// time, else the time on the monotonic clock. `void close(int fd)`. Neither waits.
template <class Fences>
class PyroDirectBuffers {
public:
    // One on the display, one it is just letting go of, one drawn into, and up to four waiting for their
    // refresh after a pause of the network: with five in all Balanced lost 360 pictures a minute at 120 fps
    // for want of a buffer. Made in turn, so a stream that never needs the last ones does not hold their memory.
    static constexpr int FIRST = 3;
    static constexpr int MAX = 7;
    static constexpr int64_t STUCK_NS = 500'000'000;
    static constexpr int64_t FORGET_NS = 500'000'000;

    struct Picture {
        int64_t ptsUs = 0;  // 0 for the picture on the display drawn again
        int64_t completedNs = 0;
        int64_t releasedNs = 0;
        int64_t targetNs = 0;
    };

    explicit PyroDirectBuffers(Fences fences = {}) : fences_(fences) {}
    PyroDirectBuffers(const PyroDirectBuffers &) = delete;
    PyroDirectBuffers &operator=(const PyroDirectBuffers &) = delete;
    ~PyroDirectBuffers() {
        for (auto &buffer : buffers_) if (buffer.fence >= 0) fences_.close(buffer.fence);
        for (auto &shown : waiting_) if (shown.fence >= 0) fences_.close(shown.fence);
    }

    int count() const { return count_; }
    bool canGrow() const { return count_ < most_; }
    // One more could not be made: it goes on with these.
    void keepCount() { most_ = count_; }

    // A buffer to draw into, -1 while none is free
    int take(int64_t nowNs) {
        std::lock_guard<std::mutex> lock(mutex_);
        for (int i = 0; i < count_; ++i) {
            Buffer &buffer = buffers_[i];
            if (buffer.state == State::Back && (buffer.fence < 0 || fences_.signalNs(buffer.fence) >= 0)) {
                if (buffer.fence >= 0) fences_.close(buffer.fence);
                buffer.fence = -1;
                buffer.state = State::Free;
            }
            if (buffer.state != State::Free) continue;
            buffer.state = State::Drawn;
            noneSinceNs_ = 0;
            return i;
        }
        if (noneSinceNs_ == 0) noneSinceNs_ = nowNs;
        return -1;
    }

    // One was just made; free at first
    void add() {
        std::lock_guard<std::mutex> lock(mutex_);
        if (count_ < MAX) buffers_[count_++].state = State::Free;
    }

    // Of a window out of view the compositor may keep them all: only the time since `inViewSinceNs`
    // counts, INT64_MAX while it is hidden.
    bool stuck(int64_t nowNs, int64_t inViewSinceNs) const {
        return noneSinceNs_ != 0 && nowNs - std::max(noneSinceNs_, inViewSinceNs) >= STUCK_NS;
    }

    // What the compositor's answer to a picture has to be told with
    struct Handed {
        uint32_t id = 0;
        int before = -1;  // The buffer that comes back with it, -1 for the first picture
    };

    // The buffer is the compositor's from here; call before it can answer.
    Handed handOver(int index, const Picture &picture, int64_t nowNs) {
        std::lock_guard<std::mutex> lock(mutex_);
        buffers_[index].state = State::Compositor;
        const Handed handed = {++lastId_, last_};
        waiting_.push_back({handed.id, picture, nowNs, false, -1});
        last_ = index;
        return handed;
    }

    // Any thread: the compositor's answer. Takes both fences: `releaseFence`, -1 when the display
    // has let go already, for the buffer before this one, and `presentFence`, -1 without one.
    void answered(const Handed &handed, int releaseFence, int presentFence) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (handed.before >= 0) {
            buffers_[handed.before].state = State::Back;
            buffers_[handed.before].fence = releaseFence;
        } else if (releaseFence >= 0) {
            fences_.close(releaseFence);
        }
        auto shown = std::find_if(waiting_.begin(), waiting_.end(),
                                  [&handed](const auto &entry) { return entry.id == handed.id; });
        if (shown != waiting_.end()) {
            shown->answered = true;
            shown->fence = presentFence;
        } else if (presentFence >= 0) {
            fences_.close(presentFence);  // Forgotten below
        }
    }

    bool pending() const {
        std::lock_guard<std::mutex> lock(mutex_);
        return !waiting_.empty();
    }

    // Calls `shown(picture, ns)` in turn for each picture the display has shown since. One that was
    // replaced before its refresh has the time of the next, and is left out as it was never seen.
    template <class Shown>
    void collect(int64_t nowNs, Shown &&shown) {
        while (true) {
            Picture picture;
            int64_t shownNs;
            {
                std::lock_guard<std::mutex> lock(mutex_);
                if (waiting_.empty()) return;
                Waiting &first = waiting_.front();
                const bool old = nowNs - first.handedNs >= FORGET_NS;
                shownNs = first.answered && first.fence >= 0 ? fences_.signalNs(first.fence) : first.answered ? 0 : -1;
                if (shownNs < 0 && !old) return;
                if (shownNs > 0 && waiting_.size() > 1) {
                    const Waiting &next = waiting_[1];
                    if (next.answered && next.fence >= 0 && fences_.signalNs(next.fence) == shownNs) shownNs = 0;
                }
                if (first.fence >= 0) fences_.close(first.fence);
                picture = first.picture;
                waiting_.pop_front();
            }
            if (shownNs > 0) shown(picture, shownNs);
        }
    }

private:
    enum class State { None, Free, Drawn, Compositor, Back };
    struct Buffer {
        State state = State::None;
        int fence = -1;
    };
    struct Waiting {
        uint32_t id;
        Picture picture;
        int64_t handedNs;
        bool answered;
        int fence;
    };

    Fences fences_;
    mutable std::mutex mutex_;
    std::array<Buffer, MAX> buffers_{};
    int count_ = 0;
    int most_ = MAX;
    int last_ = -1;
    uint32_t lastId_ = 0;
    std::deque<Waiting> waiting_;
    int64_t noneSinceNs_ = 0;
};
